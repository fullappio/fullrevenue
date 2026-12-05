//! Lifecycle / Customer Center, ported from
//! `apps/dashboard/src/pages/lifecycle/CustomerCenter.tsx` (configuration tab): support settings,
//! both screens and their ordered paths, and Save/Reset of the whole document. Path details,
//! appearance, localization, translations and preview are later blocks.

use leptos::prelude::*;
use leptos_router::hooks::use_params_map;
use wasm_bindgen_futures::spawn_local;

use crate::components::icons::Icon;
use crate::components::ui::{Menu, MenuItem, PageHead, Tag};
use crate::pages::lifecycle_lib::path_label;
use crate::pages::lifecycle_ui::Tabs;
use crate::pages::setup_ui::Check;
use crate::pages::shell::Shell;

const SCREENS: &[(&str, &str, &str)] = &[
    (
        "MANAGEMENT",
        "Customers with active subscriptions",
        "Shown when the customer has an active subscription or purchase.",
    ),
    (
        "NO_ACTIVE",
        "Customers without active subscriptions",
        "Shown when the customer has nothing active, for example after a reinstall.",
    ),
];

const PATH_TYPES: &[(&str, &str)] = &[
    ("MISSING_PURCHASE", "Missing Purchase"),
    ("REFUND_REQUEST", "Refund Request"),
    ("CHANGE_PLANS", "Change Plans"),
    ("CANCEL", "Manage"),
    ("CUSTOM_URL", "Custom URL"),
    ("CUSTOM_ACTION", "Custom Action"),
];

#[component]
pub fn CustomerCenterPage() -> impl IntoView {
    let params = use_params_map();
    view! {
        {move || {
            let id = params.read().get("id").unwrap_or_default();
            view! { <CustomerCenter project_id=id /> }
        }}
    }
}

#[component]
fn CustomerCenter(project_id: String) -> impl IntoView {
    let tab = RwSignal::new("configuration".to_string());
    let config = RwSignal::new(None::<serde_json::Value>);
    let saved = RwSignal::new(String::new());
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let project_for_load = project_id.clone();
    Effect::new(move |_| {
        let project = project_for_load.clone();
        spawn_local(async move {
            match crate::api::get::<serde_json::Value>(&format!(
                "/v2/projects/{project}/customer_center_config"
            ))
            .await
            {
                Ok(answer) => {
                    if let Some(value) = answer.get("customer_center").cloned() {
                        saved.set(print(&value));
                        config.set(Some(value));
                    }
                }
                Err(failure) => error.set(Some(failure.message)),
            }
        });
    });
    let dirty = Signal::derive(move || {
        config
            .get()
            .map(|value| print(&value) != saved.get())
            .unwrap_or(false)
    });
    let project_for_save = project_id.clone();
    let save = Callback::new(move |_| {
        let Some(current) = config.get_untracked() else {
            return;
        };
        busy.set(true);
        error.set(None);
        let project = project_for_save.clone();
        spawn_local(async move {
            match crate::api::post::<serde_json::Value, _>(
                &format!("/v2/projects/{project}/customer_center_config"),
                &serde_json::json!({ "customer_center": current }),
            )
            .await
            {
                Ok(answer) => {
                    if let Some(value) = answer.get("customer_center").cloned() {
                        saved.set(print(&value));
                        config.set(Some(value));
                    }
                }
                Err(failure) => error.set(Some(failure.message)),
            }
            busy.set(false);
        });
    });
    let project_for_reset = project_id.clone();
    let reset = Callback::new(move |_| {
        busy.set(true);
        let project = project_for_reset.clone();
        spawn_local(async move {
            match crate::api::post::<serde_json::Value, _>(
                &format!("/v2/projects/{project}/customer_center_config"),
                &serde_json::json!({ "customer_center": null }),
            )
            .await
            {
                Ok(answer) => {
                    if let Some(value) = answer.get("customer_center").cloned() {
                        saved.set(print(&value));
                        config.set(Some(value));
                    }
                }
                Err(failure) => error.set(Some(failure.message)),
            }
            busy.set(false);
        });
    });
    let project_for_shell = project_id.clone();
    let actions = view! {
        {move || dirty.get().then(|| view! { <Tag tone="gold">"Unsaved changes"</Tag> })}
        <button type="button" class="btn btn-line" disabled=move || config.get().is_none()><Icon name="phone" />"Preview"</button>
        <button type="button" class="btn btn-line" disabled=move || config.get().is_none() || busy.get() on:click=move |_| reset.run(())>"Reset configuration"</button>
        <button type="button" class="btn btn-dark" disabled=move || !dirty.get() || busy.get() on:click=move |_| save.run(())>{move || if busy.get() { "Saving…" } else { "Save changes" }}</button>
    }.into_any();
    let tabs_project = project_id.clone();
    view! {
        <Shell title="Customer Center" project_id=project_for_shell>
            <div class="page">
                <PageHead
                    title="Customer Center"
                    sub="The screen where customers manage their subscription inside your app. The SDK loads this configuration each time the screen opens."
                    actions=actions
                />
                <Tabs
                    label="Customer Center".to_string()
                    id_base="cc".to_string()
                    value=Signal::derive(move || tab.get())
                    tabs=vec![("configuration".to_string(),"Configuration".to_string()),("appearance".to_string(),"Appearance".to_string()),("localization".to_string(),"Localization".to_string())]
                    on_change=Callback::new(move |value| tab.set(value))
                />
                {move || error.get().map(|message| view! { <div class="banner err" role="alert"><div><b>{message}</b></div></div> })}
                <div role="tabpanel" id=move || format!("cc-{}-panel", tab.get()) aria-labelledby=move || format!("cc-{}", tab.get()) class="stack">
                    {move || config.get().map(|_cfg| match tab.get().as_str() {
                        "configuration" => view! { <Configuration config=config /> }.into_any(),
                        "appearance" => view! { <div class="panel pb"><p class="section-sub">"The appearance editor is a later block. The current colours are kept when you save."</p></div> }.into_any(),
                        _ => view! { <div class="panel pb"><p class="section-sub">"The localization editor is a later block. The current strings are kept when you save."</p></div> }.into_any(),
                    }).unwrap_or_else(|| view! { <div class="panel pb" aria-busy="true"><span class="sk line"></span></div> }.into_any())}
                </div>
            </div>
            {let _ = tabs_project; ""}
        </Shell>
    }
}

fn print(value: &serde_json::Value) -> String {
    serde_json::to_string(value).unwrap_or_default()
}

#[component]
fn Configuration(config: RwSignal<Option<serde_json::Value>>) -> impl IntoView {
    let set_support = move |key: &'static str, value: serde_json::Value| {
        config.update(move |current| {
            if let Some(value_ref) = current.as_mut() {
                value_ref["support"][key] = value;
            }
        });
    };
    view! {
        <div class="two cc-two">
            <div class="stack">
                {move || config.get().map(|cfg| {
                    let support = cfg.get("support").cloned().unwrap_or(serde_json::json!({}));
                    view! {
                        <section class="panel">
                            <div class="ph"><b>"Support"</b></div>
                            <div class="pb">
                                <div class="stack tight">
                                    <div class="field">
                                        <label for="cc-email">"Support email"</label>
                                        <input id="cc-email" class="input" type="email" prop:value=support.get("email").and_then(|value| value.as_str()).unwrap_or("").to_string() on:input=move |event| set_support("email", serde_json::json!(event_target_value(&event))) />
                                        <span class="hint">"Where the Contact support button sends mail. Ticket settings are under Lifecycle › Support."</span>
                                    </div>
                                    <Check checked=support.get("should_warn_customer_to_update").and_then(|value| value.as_bool()).unwrap_or(false) label="Warn customers on an old app version".to_string() hint="Asks them to update before they contact support.".to_string() on_change=Callback::new(move |value| set_support("should_warn_customer_to_update", serde_json::json!(value))) />
                                    <Check checked=support.get("display_purchase_history_link").and_then(|value| value.as_bool()).unwrap_or(false) label="Show purchase history".to_string() hint="A link to every past purchase of the customer.".to_string() on_change=Callback::new(move |value| set_support("display_purchase_history_link", serde_json::json!(value))) />
                                    <Check checked=support.get("display_user_details_section").and_then(|value| value.as_bool()).unwrap_or(false) label="Show the user details section".to_string() hint="The customer's user ID and first purchase date. iOS only.".to_string() on_change=Callback::new(move |value| set_support("display_user_details_section", serde_json::json!(value))) />
                                </div>
                            </div>
                        </section>
                    }
                })}
                {SCREENS.iter().map(|(key, title, sub)| view! {
                    <ScreenPanel config=config key=*key title=*title sub=*sub />
                }).collect_view()}
            </div>
            <div class="cc-side">
                <section class="panel">
                    <div class="ph"><b>"Path settings"</b></div>
                    <div class="pb"><p class="subtle" style="margin: 0; font-size: 13px">"Select a path to edit its button text, translations and what it does."</p></div>
                </section>
            </div>
        </div>
    }
}

#[component]
fn ScreenPanel(
    config: RwSignal<Option<serde_json::Value>>,
    key: &'static str,
    title: &'static str,
    sub: &'static str,
) -> impl IntoView {
    view! {
        <section class="panel" aria-label=title>
            <div class="ph"><b>{title}</b><span class="subtle cc-ph-tag">{key}</span></div>
            <div class="pb stack">
                <p class="section-sub">{sub}</p>
                {move || config.get().and_then(|cfg| cfg.get("screens").and_then(|screens| screens.get(key)).cloned()).map(|screen| {
                    let screen_title = screen.get("title").and_then(|value| value.as_str()).unwrap_or("").to_string();
                    let subtitle = screen.get("subtitle").and_then(|value| value.as_str()).unwrap_or("").to_string();
                    let paths = screen.get("paths").and_then(|value| value.as_array()).cloned().unwrap_or_default();
                    view! {
                        <>
                            <div class="form-grid">
                                <div class="field">
                                    <label for=format!("cc-{key}-title")>"Screen title"</label>
                                    <input id=format!("cc-{key}-title") class="input" prop:value=screen_title on:input=move |event| {
                                        let value = event_target_value(&event);
                                        config.update(move |current| { if let Some(cfg) = current.as_mut() { cfg["screens"][key]["title"] = serde_json::json!(value); } });
                                    } />
                                    <span class="hint"><button type="button" class="linkbtn label-link">"Edit translations"</button></span>
                                </div>
                                <div class="field">
                                    <label for=format!("cc-{key}-sub")>"Subtitle"</label>
                                    <input id=format!("cc-{key}-sub") class="input" placeholder="Optional" prop:value=subtitle on:input=move |event| {
                                        let value = event_target_value(&event);
                                        config.update(move |current| { if let Some(cfg) = current.as_mut() { cfg["screens"][key]["subtitle"] = serde_json::json!(value); } });
                                    } />
                                    <span class="hint"><button type="button" class="linkbtn label-link">"Edit translations"</button></span>
                                </div>
                            </div>
                            <div>
                                <div class="label" style="margin-bottom: 8px">"Management options"</div>
                                {if paths.is_empty() {
                                    view! { <p class="subtle" style="margin: 0 0 8px; font-size: 13px">"No paths: customers only see Contact support."</p> }.into_any()
                                } else {
                                    view! {
                                        <ol class="policy-list cc-paths" aria-label=format!("{title}: paths in order")>
                                            {paths.iter().enumerate().map(|(index, path)| {
                                                let id = path.get("id").and_then(|value| value.as_str()).unwrap_or("").to_string();
                                                let path_title = path.get("title").and_then(|value| value.as_str()).unwrap_or("").to_string();
                                                let kind = path.get("type").and_then(|value| value.as_str()).unwrap_or("").to_string();
                                                let detail = match kind.as_str() {
                                                    "CUSTOM_URL" => path.get("url").and_then(|value| value.as_str()).map(|url| format!("{} · {}", path_label(&kind), url)).unwrap_or_else(|| path_label(&kind).to_string()),
                                                    "CUSTOM_ACTION" => path.get("action_identifier").and_then(|value| value.as_str()).map(|action| format!("{} · {}", path_label(&kind), action)).unwrap_or_else(|| path_label(&kind).to_string()),
                                                    _ => path_label(&kind).to_string(),
                                                };
                                                view! {
                                                    <li class="policy cc-path" data-path=id.clone()>
                                                        <div class="policy-h">
                                                            <span class="ib grip" title="Drag to reorder" aria-hidden="true"><Icon name="grip" /></span>
                                                            <span class="pos">{index + 1}</span>
                                                            <button type="button" class="cc-path-b" aria-pressed="false">
                                                                <b>{if path_title.is_empty() { view! { <span class="subtle">"No button text"</span> }.into_any() } else { path_title.into_any() }}</b>
                                                                <small>{detail}</small>
                                                            </button>
                                                            <button type="button" class="ib" aria-label=format!("Move {} up", path.get("title").and_then(|value| value.as_str()).unwrap_or(&path_label(&kind))) disabled=index == 0><Icon name="up" /></button>
                                                            <button type="button" class="ib" aria-label=format!("Move {} down", path.get("title").and_then(|value| value.as_str()).unwrap_or(&path_label(&kind)))><Icon name="down" /></button>
                                                            <button type="button" class="ib" aria-label=format!("Delete {}", path.get("title").and_then(|value| value.as_str()).unwrap_or(&path_label(&kind)))><Icon name="trash" /></button>
                                                        </div>
                                                    </li>
                                                }
                                            }).collect_view()}
                                        </ol>
                                    }.into_any()
                                }}
                                <div style="margin-top: 8px">
                                    <Menu label=format!("Add path to {title}") text="Add path".to_string() items=PATH_TYPES.iter().map(|(_kind, label)| MenuItem::action(label, "plus", Callback::new(|_| ()))).collect() />
                                </div>
                            </div>
                        </>
                    }
                })}
            </div>
        </section>
    }
}
