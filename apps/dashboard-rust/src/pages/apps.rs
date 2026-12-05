//! Apps, ported from `apps/dashboard/src/pages/setup/Apps.tsx`: the table of store apps with their
//! ids, public SDK keys and setup state, the SDK compatibility panel, the Add app dialog and the
//! empty, loading and error states.

use std::collections::HashMap;

use leptos::prelude::*;
use leptos_router::hooks::{use_navigate, use_params_map, use_query_map};
use leptos_router::NavigateOptions;
use wasm_bindgen_futures::spawn_local;

use crate::api;
use crate::components::icons::Icon;
use crate::components::ui::Dialog;
use crate::fmt;
use crate::pages::setup_lib::{self, setup_state, store, App, PublicKey, SdkVersion, SetupHealth};
use crate::pages::setup_ui::SecretText;
use crate::pages::shell::Shell;

#[component]
pub fn AppsPage() -> impl IntoView {
    let params = use_params_map();
    view! {
        {move || {
            let id = params.read().get("id").unwrap_or_default();
            view! { <Apps project_id=id /> }
        }}
    }
}

#[component]
fn Apps(project_id: String) -> impl IntoView {
    let apps = RwSignal::new(None::<Vec<App>>);
    let error = RwSignal::new(None::<String>);
    let health = RwSignal::new(None::<SetupHealth>);
    let adding = RwSignal::new(None::<String>);
    let reload = RwSignal::new(0_u32);
    let navigate = use_navigate();
    let navigate_for_add = navigate.clone();
    let query = use_query_map();

    let project_for_load = project_id.clone();
    Effect::new(move |_| {
        let _ = reload.get();
        let project = project_for_load.clone();
        apps.set(None);
        error.set(None);
        spawn_local(async move {
            match setup_lib::apps(&project).await {
                Ok(items) => apps.set(Some(items)),
                Err(failure) => error.set(Some(failure.message)),
            }
        });
        let project = project_for_load.clone();
        spawn_local(async move {
            if let Ok(items) = setup_lib::setup_health(&project).await {
                health.set(Some(items));
            }
        });
    });

    // `?add` (or `?add=<store>`) opens Add app directly; the parameter is removed once read.
    let project_for_add = project_id.clone();
    Effect::new(move |_| {
        let add = query.with(|params| params.get("add"));
        if let Some(value) = add {
            adding.set(Some(if ADDABLE.contains(&value.as_str()) {
                value
            } else {
                "app_store".to_string()
            }));
            navigate_for_add(
                &format!("/projects/{project_for_add}/apps"),
                NavigateOptions {
                    replace: true,
                    ..Default::default()
                },
            );
        }
    });

    let project_for_shell = project_id.clone();
    let project_for_row = project_id.clone();
    let project_for_dialog = project_id.clone();

    view! {
        <Shell title="Apps" project_id=project_for_shell>
            <div class="page">
                <div class="head">
                    <div>
                        <h1>"Apps"</h1>
                        <p>"Connect each store where your app sells. Every app gets its own public SDK key; products, entitlements and customers are shared across the project."</p>
                    </div>
                    {move || {
                        let has = apps.get().map(|items| !items.is_empty()).unwrap_or(false);
                        has.then(|| view! {
                            <div class="actions">
                                <button type="button" class="btn btn-dark" on:click=move |_| adding.set(Some("app_store".to_string()))>
                                    <Icon name="plus" />"Add app"
                                </button>
                            </div>
                        })
                    }}
                </div>
                {move || {
                    if let Some(message) = error.get() {
                        return view! {
                            <div class="banner err" role="alert">
                                "The apps could not be loaded: "{message}{" "}
                                <button type="button" class="linkish" on:click=move |_| reload.update(|value| *value += 1)>"Try again"</button>
                            </div>
                        }.into_any();
                    }
                    match apps.get() {
                        None => view! { <div class="panel pb subtle">"Loading apps…"</div> }.into_any(),
                        Some(items) if items.is_empty() => view! {
                            <div class="empty">
                                <h3>"Add your first app"</h3>
                                <p>"Pick the store your app sells through. You will get a public SDK key and step-by-step setup for that store. No store account yet? Start with a Test Store app."</p>
                                <div class="hrow" style="justify-content: center">
                                    <button type="button" class="btn btn-dark" on:click=move |_| adding.set(Some("app_store".to_string()))><Icon name="plus" />"Add app"</button>
                                    <button type="button" class="btn btn-line" on:click=move |_| adding.set(Some("test_store".to_string()))>"Create Test Store app"</button>
                                </div>
                            </div>
                        }.into_any(),
                        Some(items) => {
                            let health_now = health.get();
                            let has_test = items.iter().any(|app| app.kind == "test_store");
                            view! {
                                <div class="panel tbl">
                                    <table>
                                        <thead><tr><th>"Name"</th><th>"App ID · bundle ID"</th><th>"Public SDK key"</th><th>"Setup"</th></tr></thead>
                                        <tbody>
                                            {items.into_iter().map(|app| {
                                                let id = app.id.clone();
                                                let kind = app.kind.clone();
                                                let name = app.name.clone();
                                                let path = format!("/projects/{project_for_row}/apps/{}", crate::fmt::encode_uri_component(&id));
                                                let navigate_click = navigate.clone();
                                                let navigate_key = navigate.clone();
                                                let path_click = path.clone();
                                                let path_key = path.clone();
                                                let store_id = setup_lib::store_id(&app);
                                                let state = setup_state(&app, health_now.as_ref().and_then(|health| health.apps.iter().find(|item| item.id == id)));
                                                let app_id_cell = id.clone();
                                                let app_id_copy = id.clone();
                                                let title = state.1.clone();
                                                view! {
                                                    <tr class="row" tabindex="0" on:click=move |_| navigate_click(&path_click, Default::default()) on:keydown=move |event| {
                                                        if event.key() == "Enter" {
                                                            navigate_key(&path_key, Default::default());
                                                        }
                                                    }>
                                                        <td><StoreCell name=name.clone() kind=kind.clone() /></td>
                                                        <td class="id w2">
                                                            <span class="appids" on:click=move |event| event.stop_propagation()>
                                                                <span class="hrow">
                                                                    {app_id_cell}
                                                                    <crate::pages::settings_bits::CopyButton value=app_id_copy label="Copy app ID".to_string() />
                                                                </span>
                                                                {store_id.map(|store_id| {
                                                                    let label = format!("Copy {}", copy_id_label(&kind));
                                                                    view! {
                                                                        <span class="hrow subtle">
                                                                            {store_id.clone()}
                                                                            <crate::pages::settings_bits::CopyButton value=store_id label=label />
                                                                        </span>
                                                                    }
                                                                })}
                                                            </span>
                                                        </td>
                                                        <td class="w2"><KeyCell project_id=project_for_row.clone() app_id=id.clone() /></td>
                                                        <td class="w2 apps-setup">
                                                            <span title=title><StatusLine tone=state.0 text=state.1 /></span>
                                                        </td>
                                                    </tr>
                                                }
                                            }).collect_view()}
                                        </tbody>
                                    </table>
                                </div>
                                {health_now.as_ref().map(|health| view! { <SdkCompatibility list=health.sdk_versions.clone() apps=items_for_sdk(health) /> })}
                                {(!has_test).then(|| view! {
                                    <section class="panel">
                                        <div class="ph"><b>"Test without a store"</b></div>
                                        <div class="pb hrow between">
                                            <p class="section-sub">"A Test Store app lets you buy your own products for free, with no App Store or Google Play account. Test purchases show up as sandbox data."</p>
                                            <button type="button" class="btn btn-line" on:click=move |_| adding.set(Some("test_store".to_string()))>"Create Test Store app"</button>
                                        </div>
                                    </section>
                                })}
                            }.into_any()
                        }
                    }
                }}
            </div>
            {move || adding.get().map(|initial| view! {
                <AddAppDialog project_id=project_for_dialog.clone() initial=initial on_close=Callback::new(move |_| adding.set(None)) />
            })}
        </Shell>
    }
}

// `items` was moved into the table above; the compatibility panel only needs the app names.
fn items_for_sdk(health: &SetupHealth) -> Vec<App> {
    health
        .apps
        .iter()
        .map(|app| App {
            id: app.id.clone(),
            name: app.name.clone(),
            kind: app.kind.clone(),
            ..Default::default()
        })
        .collect()
}

const ADDABLE: &[&str] = &[
    "app_store",
    "play_store",
    "test_store",
    "amazon",
    "galaxy",
    "roku",
    "stripe",
    "paddle",
];

struct Choice {
    kind: &'static str,
    label: &'static str,
    text: &'static str,
}

const CHOICES: &[Choice] = &[
    Choice {
        kind: "app_store",
        label: "App Store",
        text: "iPhone, iPad, Mac, Apple TV and Vision Pro apps.",
    },
    Choice {
        kind: "play_store",
        label: "Google Play",
        text: "Android apps sold through Google Play.",
    },
    Choice {
        kind: "test_store",
        label: "Test Store",
        text: "Try purchases without any store. Nothing is charged.",
    },
    Choice {
        kind: "amazon",
        label: "Amazon Appstore",
        text: "Fire tablets and Fire TV.",
    },
    Choice {
        kind: "galaxy",
        label: "Galaxy Store",
        text: "Android apps sold in the Samsung Galaxy Store.",
    },
    Choice {
        kind: "roku",
        label: "Roku",
        text: "Roku channels with Roku Pay.",
    },
    Choice {
        kind: "stripe",
        label: "Stripe",
        text: "Subscriptions sold with your own Stripe account.",
    },
    Choice {
        kind: "paddle",
        label: "Paddle",
        text: "Web sales through Paddle Billing, tax handled.",
    },
];

#[component]
pub fn StoreCell(name: String, kind: String) -> impl IntoView {
    let info = store(&kind);
    view! {
        <span class="appcell">
            <span class="tile"><Icon name=info.icon /></span>
            <span><b>{name}</b><small>{info.label}</small></span>
        </span>
    }
}

#[component]
pub fn KeyCell(project_id: String, app_id: String) -> impl IntoView {
    let key = RwSignal::new(None::<Option<PublicKey>>);
    let project = project_id.clone();
    let app = app_id.clone();
    Effect::new(move |_| {
        let project = project.clone();
        let app = app.clone();
        spawn_local(async move {
            match setup_lib::public_key(&project, &app).await {
                Ok(found) => key.set(Some(found)),
                Err(_) => key.set(Some(None)),
            }
        });
    });
    view! {
        {move || match key.get() {
            None => view! { <span class="subtle">"Loading…"</span> }.into_any(),
            Some(None) => view! { <span class="subtle">"—"</span> }.into_any(),
            Some(Some(key)) => view! { <SecretText value=key.key label="public SDK key".to_string() /> }.into_any(),
        }}
    }
}

#[component]
fn StatusLine(tone: &'static str, text: String) -> impl IntoView {
    let class = format!("status s-{tone}");
    view! {
        <p class=class role="status"><i class=format!("dot {tone}")></i><span>{text}</span></p>
    }
}

#[component]
pub fn AddAppDialog(project_id: String, initial: String, on_close: Callback<()>) -> impl IntoView {
    let kind = RwSignal::new(initial.clone());
    let name = RwSignal::new(if initial == "test_store" {
        "Test Store".to_string()
    } else {
        String::new()
    });
    let store_id = RwSignal::new(String::new());
    let name_error = RwSignal::new(None::<String>);
    let id_error = RwSignal::new(None::<String>);
    let form_error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let navigate = use_navigate();
    let project_for_submit = project_id.clone();
    let close = on_close;

    let submit = move |event: web_sys::SubmitEvent| {
        event.prevent_default();
        if busy.get_untracked() {
            return;
        }
        let kind_value = kind.get_untracked();
        let info = store(&kind_value);
        let name_value = name.get_untracked().trim().to_string();
        let id_value = store_id.get_untracked().trim().to_string();
        let mut errors = 0;
        if name_value.is_empty() {
            name_error.set(Some(
                "Give the app a name, for example Scanner iOS.".to_string(),
            ));
            errors += 1;
        } else {
            name_error.set(None);
        }
        if let Some(field) = info.id_field {
            let valid = if field == "bundle_id" {
                valid_bundle(&id_value)
            } else {
                valid_package(&id_value)
            };
            if !valid {
                let message = if id_value.is_empty() {
                    match kind_value.as_str() {
                        "amazon" => {
                            "Enter the package name from the Amazon Appstore Console.".to_string()
                        }
                        "galaxy" => {
                            "Enter the package name from Samsung Seller Portal.".to_string()
                        }
                        "play_store" => "Enter the package name from Play Console.".to_string(),
                        _ => "Enter the bundle ID from Xcode.".to_string(),
                    }
                } else if field == "bundle_id" {
                    "A bundle ID looks like com.company.app.".to_string()
                } else {
                    "A package name looks like com.company.app (letters, digits and underscores)."
                        .to_string()
                };
                id_error.set(Some(message));
                errors += 1;
            } else {
                id_error.set(None);
            }
        }
        if errors > 0 {
            return;
        }
        busy.set(true);
        form_error.set(None);
        let path = format!("/v2/projects/{project_for_submit}/apps");
        let navigate = navigate.clone();
        let project_for_nav = project_for_submit.clone();
        let name_for_toast = name_value.clone();
        let kind_for_toast = kind_value.clone();
        spawn_local(async move {
            let mut body = serde_json::json!({ "name": name_value, "type": kind_value.clone() });
            if let Some(field) = store(&kind_value).id_field {
                body[kind_value.as_str()] = serde_json::json!({ field: id_value });
            }
            match api::post::<App, _>(&path, &body).await {
                Ok(app) => {
                    let _ = name_for_toast;
                    let _ = kind_for_toast;
                    navigate(
                        &format!(
                            "/projects/{}/apps/{}",
                            project_for_nav,
                            crate::fmt::encode_uri_component(&app.id)
                        ),
                        NavigateOptions::default(),
                    );
                }
                Err(failure) => {
                    form_error.set(Some(failure.message));
                    busy.set(false);
                }
            }
        });
    };

    let kind_for_view = kind;
    let store_id_for_view = store_id;
    let info = move || store(&kind_for_view.get()).clone();
    let id_label = move || info().id_label.unwrap_or("").to_string();
    let id_hint = move || {
        let kind_value = kind_for_view.get();
        if info().id_field == Some("bundle_id") {
            "In Xcode: your target → General → Bundle Identifier.".to_string()
        } else if kind_value == "amazon" {
            "In the Amazon Appstore Console: your app's package name, like com.company.app."
                .to_string()
        } else if kind_value == "galaxy" {
            "In Samsung Seller Portal: your app's package name, like com.company.app.".to_string()
        } else {
            "In Play Console: the id under your app's name, like com.company.app.".to_string()
        }
    };
    let has_id_field = move || info().id_field.is_some();
    let placeholder = move || {
        let kind_value = kind_for_view.get();
        match kind_value.as_str() {
            "play_store" => "Scanner Android",
            "amazon" => "Scanner Fire",
            "galaxy" => "Scanner Galaxy",
            "roku" => "Scanner TV",
            "stripe" => "Scanner Web",
            "paddle" => "Scanner Web",
            "test_store" => "Test Store",
            _ => "Scanner iOS",
        }
    };

    let footer = view! {
        <button type="button" class="btn btn-line" on:click=move |_| close.run(())>"Cancel"</button>
        <button type="submit" form="add-app" class="btn btn-dark" disabled=move || busy.get()>{move || if busy.get() { "Adding…" } else { "Add app" }}</button>
    }.into_any();

    view! {
        <Dialog title="Add an app" footer=footer on_close=on_close>
            <form id="add-app" class="stack" on:submit=submit novalidate=true>
                <div class="choice" role="group" aria-label="Store">
                    {CHOICES.iter().map(|choice| {
                        let choice_kind = choice.kind;
                        let choice_label = choice.label;
                        let choice_text = choice.text;
                        let info = store(choice_kind);
                        view! {
                            <button
                                type="button"
                                aria-pressed=move || (kind_for_view.get() == choice_kind).to_string()
                                aria-label=choice_label
                                title=choice_text
                                on:click=move |_| {
                                    kind_for_view.set(choice_kind.to_string());
                                    name_error.set(None);
                                    id_error.set(None);
                                    form_error.set(None);
                                    if choice_kind == "test_store" && name.get_untracked().is_empty() {
                                        name.set("Test Store".to_string());
                                    }
                                }
                            >
                                <Icon name=info.icon />
                                <span><b>{choice_label}</b><small>{choice_text}</small></span>
                            </button>
                        }
                    }).collect_view()}
                </div>
                <div class="field">
                    <label for="app-name">"App name"</label>
                    <input id="app-name" class="input" maxlength="255" placeholder=placeholder prop:value=move || name.get() on:input=move |event| { name.set(event_target_value(&event)); name_error.set(None); } aria-invalid=move || name_error.get().is_some().to_string() />
                    <span class="hint">"Only you see this name. It helps tell your iOS and Android apps apart."</span>
                    {move || name_error.get().map(|error| view! { <span class="err" role="alert">{error}</span> })}
                </div>
                {move || has_id_field().then(|| view! {
                    <div class="field">
                        <label for="app-store-id">{id_label()}</label>
                        <input id="app-store-id" class="input mono" placeholder="com.company.app" autocomplete="off" spellcheck="false" prop:value=move || store_id_for_view.get() on:input=move |event| { store_id_for_view.set(event_target_value(&event)); id_error.set(None); } aria-invalid=move || id_error.get().is_some().to_string() />
                        <span class="hint">{id_hint()}</span>
                        {move || id_error.get().map(|error| view! { <span class="err" role="alert">{error}</span> })}
                    </div>
                })}
                {move || (kind_for_view.get() == "paddle").then(|| view! { <p class="section-sub">"Connect your Paddle account with an API key on the next page. Your backend posts each Paddle subscription or transaction, and Paddle's notifications keep it current."</p> })}
                {move || (kind_for_view.get() == "roku").then(|| view! { <p class="section-sub">"Add your Roku Pay API key on the next page. The Roku SDK posts each purchase, and Roku's push notifications keep it current."</p> })}
                {move || (kind_for_view.get() == "stripe").then(|| view! { <p class="section-sub">"Connect your own Stripe account with a restricted API key on the next page. Your backend posts each subscription or Checkout Session, and Stripe's webhooks keep it current."</p> })}
                {move || (kind_for_view.get() == "test_store").then(|| view! { <p class="section-sub">"A Test Store app needs no store account. Use its key in a debug build to buy your products for free and see them here as sandbox purchases."</p> })}
                {move || form_error.get().map(|error| view! { <div class="banner err" role="alert">{error}</div> })}
            </form>
        </Dialog>
    }
}

fn copy_id_label(kind: &str) -> String {
    let label = match kind {
        "play_store" | "amazon" | "galaxy" => "Package name",
        _ => "Bundle ID",
    };
    let mut chars = label.chars();
    match chars.next() {
        Some(first) => format!("{}{}", first.to_ascii_lowercase(), chars.as_str()),
        None => String::new(),
    }
}

fn valid_bundle(value: &str) -> bool {
    let parts = value.split('.').collect::<Vec<_>>();
    parts.len() >= 2
        && parts.iter().all(|part| {
            !part.is_empty()
                && part
                    .chars()
                    .all(|ch| ch.is_ascii_alphanumeric() || ch == '-')
        })
}

fn valid_package(value: &str) -> bool {
    let parts = value.split('.').collect::<Vec<_>>();
    parts.len() >= 2
        && parts.iter().all(|part| {
            let mut chars = part.chars();
            matches!(chars.next(), Some(first) if first.is_ascii_alphabetic())
                && chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
        })
}

// ---- SDK compatibility --------------------------------------------------------------------------

#[derive(Clone)]
struct SdkGroup {
    platform: String,
    package: String,
    latest: SdkVersion,
    popular: SdkVersion,
    share: Option<f64>,
    builds: Vec<SdkVersion>,
    untested: Vec<String>,
    caveats: Vec<String>,
}

fn platform_label(platform: &str) -> String {
    match platform.to_lowercase().as_str() {
        "ios" => "iOS".to_string(),
        "android" => "Android".to_string(),
        "amazon" => "Amazon".to_string(),
        "macos" => "macOS".to_string(),
        "tvos" => "tvOS".to_string(),
        "watchos" => "watchOS".to_string(),
        "visionos" => "visionOS".to_string(),
        "uikitformac" => "Mac Catalyst".to_string(),
        "web" => "Web".to_string(),
        "roku" => "Roku".to_string(),
        _ => platform.to_string(),
    }
}

fn sdk_package(version: &SdkVersion) -> String {
    let flavor = version.platform_flavor.to_lowercase();
    let by_flavor = match flavor.as_str() {
        "react-native" => Some("react-native-purchases"),
        "flutter" => Some("purchases_flutter"),
        "capacitor" => Some("purchases-capacitor"),
        "unity" => Some("purchases-unity"),
        "cordova" => Some("cordova-plugin-purchases"),
        "kmp" => Some("purchases-kmp"),
        "purchases-js" => Some("purchases-js"),
        _ => None,
    };
    if let Some(package) = by_flavor {
        return package.to_string();
    }
    let platform = version.platform.to_lowercase();
    if platform == "android" || platform == "amazon" {
        return "purchases-android".to_string();
    }
    if platform == "roku" {
        return "purchases-roku".to_string();
    }
    if matches!(
        platform.as_str(),
        "ios" | "watchos" | "tvos" | "macos" | "uikitformac" | "visionos"
    ) {
        return "purchases-ios".to_string();
    }
    if flavor == "native" {
        version.platform.clone()
    } else {
        version.platform_flavor.clone()
    }
}

fn shown_version(version: &SdkVersion) -> String {
    if version.platform_flavor != "native" {
        version
            .platform_flavor_version
            .clone()
            .unwrap_or_else(|| version.sdk_version.clone())
    } else {
        version.sdk_version.clone()
    }
}

fn semver_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    let split = |value: &str| {
        value
            .split(['.', '-'])
            .map(|part| part.parse::<i64>().unwrap_or(0))
            .collect::<Vec<_>>()
    };
    let a = split(a);
    let b = split(b);
    for index in 0..a.len().max(b.len()) {
        let left = a.get(index).copied().unwrap_or(0);
        let right = b.get(index).copied().unwrap_or(0);
        if left != right {
            return left.cmp(&right);
        }
    }
    std::cmp::Ordering::Equal
}

fn sdk_groups(list: &[SdkVersion]) -> Vec<SdkGroup> {
    let mut groups: HashMap<String, Vec<SdkVersion>> = HashMap::new();
    for version in list {
        let key = format!(
            "{}|{}",
            version.platform.to_lowercase(),
            sdk_package(version)
        );
        groups.entry(key).or_default().push(version.clone());
    }
    let mut out = groups
        .values()
        .map(|builds| {
            let builds = builds.clone();
            let mut by_version: HashMap<String, (SdkVersion, f64)> = HashMap::new();
            for build in &builds {
                let shown = shown_version(build);
                let entry = by_version
                    .entry(shown)
                    .or_insert_with(|| (build.clone(), build.customers_30d));
                entry.1 = entry.1.max(build.customers_30d);
                if build.last_seen_at > entry.0.last_seen_at {
                    entry.0.last_seen_at = build.last_seen_at;
                }
            }
            let mut versions = by_version.into_values().collect::<Vec<_>>();
            versions.sort_by(|(a, _), (b, _)| semver_cmp(&shown_version(a), &shown_version(b)));
            let latest = versions
                .last()
                .map(|(version, _)| version.clone())
                .unwrap_or_default();
            let total = versions.iter().map(|(_, count)| *count).sum::<f64>();
            let popular = if total > 0.0 {
                versions
                    .iter()
                    .max_by(|(_, a), (_, b)| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal))
                    .map(|(version, _)| version.clone())
                    .unwrap_or_default()
            } else {
                versions
                    .iter()
                    .max_by(|(a, _), (b, _)| {
                        a.last_seen_at
                            .partial_cmp(&b.last_seen_at)
                            .unwrap_or(std::cmp::Ordering::Equal)
                    })
                    .map(|(version, _)| version.clone())
                    .unwrap_or_default()
            };
            let share = (total > 0.0).then(|| {
                let count = versions
                    .iter()
                    .find(|(version, _)| version.sdk_version == popular.sdk_version)
                    .map(|(_, count)| *count)
                    .unwrap_or(0.0);
                count / total
            });
            let mut untested = versions
                .iter()
                .filter(|(version, _)| version.support != "verified")
                .map(|(version, _)| shown_version(version))
                .collect::<Vec<_>>();
            untested.sort();
            untested.dedup();
            let mut caveats = builds
                .iter()
                .flat_map(|build| build.caveats.clone())
                .collect::<Vec<_>>();
            caveats.sort();
            caveats.dedup();
            let mut builds = builds;
            builds.sort_by(|a, b| {
                b.last_seen_at
                    .partial_cmp(&a.last_seen_at)
                    .unwrap_or(std::cmp::Ordering::Equal)
            });
            SdkGroup {
                platform: builds
                    .first()
                    .map(|build| build.platform.clone())
                    .unwrap_or_default(),
                package: builds.first().map(sdk_package).unwrap_or_default(),
                latest,
                popular,
                share,
                builds,
                untested,
                caveats,
            }
        })
        .collect::<Vec<_>>();
    out.sort_by(|a, b| {
        a.platform
            .to_lowercase()
            .cmp(&b.platform.to_lowercase())
            .then(a.package.cmp(&b.package))
    });
    out
}

fn percent(value: f64) -> String {
    if value == 1.0 {
        "100%".to_string()
    } else {
        format!("{:.1}%", value * 100.0)
    }
}

#[component]
fn SdkCompatibility(list: Vec<SdkVersion>, apps: Vec<App>) -> impl IntoView {
    let groups = sdk_groups(&list);
    let caveats = {
        let mut caveats = groups
            .iter()
            .flat_map(|group| group.caveats.clone())
            .collect::<Vec<_>>();
        caveats.sort();
        caveats.dedup();
        caveats
    };
    let total_builds = groups.iter().map(|group| group.builds.len()).sum::<usize>();
    let names = std::sync::Arc::new(
        apps.iter()
            .map(|app| (app.id.clone(), app.name.clone()))
            .collect::<HashMap<String, String>>(),
    );
    let names_for_builds = names.clone();
    let caveats_for_disclosure = caveats.clone();
    let groups_for_rows = groups.clone();
    let groups_for_builds = groups;
    view! {
        <section class="panel" aria-labelledby="sdk-compat-h">
            <div class="ph"><b id="sdk-compat-h">"SDK compatibility"</b><span class="link">"Last 30 days"</span></div>
            {if groups_for_rows.is_empty() {
                view! {
                    <div class="pb"><p class="section-sub">"No SDK has called this project yet. Run your app with the proxy URL set and its SDK and version show up here within a minute."</p></div>
                }.into_any()
            } else {
                view! {
                    <>
                        <div class="tbl">
                            <table>
                                <thead><tr><th>"Platform"</th><th>"SDK"</th><th>"Latest version"</th><th>"Most used version"</th><th>"Support"</th></tr></thead>
                                <tbody>
                                    {groups_for_rows.into_iter().map(|group| {
                                        let popular = shown_version(&group.popular);
                                        let share = group.share.map(|share| view! { <span class="subtle">" ("{percent(share)}")"</span> });
                                        view! {
                                            <tr>
                                                <td>{platform_label(&group.platform)}</td>
                                                <td class="id">{group.package.clone()}</td>
                                                <td class="id">{shown_version(&group.latest)}</td>
                                                <td class="id">{popular}{share}</td>
                                                <td>{if group.untested.is_empty() {
                                                    view! { <crate::components::ui::Tag tone="up">"Supported"</crate::components::ui::Tag> }.into_any()
                                                } else {
                                                    view! { <span title=format!("Versions our contract tests do not cover yet: {}. They use the same protocol and are expected to work.", group.untested.join(", "))><crate::components::ui::Tag tone="info">"Untested version"</crate::components::ui::Tag></span> }.into_any()
                                                }}</td>
                                            </tr>
                                        }
                                    }).collect_view()}
                                </tbody>
                            </table>
                        </div>
                        {(!caveats_for_disclosure.is_empty()).then(|| view! {
                            <crate::pages::setup_ui::Disclosure
                                title="What differs with the stock SDK (proxy mode)".to_string()
                                sub=format!("{} {}. The FullRevenue SDK forks remove all of them.", caveats_for_disclosure.len(), if caveats_for_disclosure.len() == 1 { "note" } else { "notes" })
                            >
                                <ul class="notes">{caveats_for_disclosure.iter().map(|caveat| view! { <li>{caveat.clone()}</li> }).collect_view()}</ul>
                            </crate::pages::setup_ui::Disclosure>
                        })}
                        <crate::pages::setup_ui::Disclosure
                            title="Every SDK build".to_string()
                            sub=format!("{total_builds} builds, newest first")
                        >
                            <div class="tbl">
                                <table>
                                    <thead><tr><th>"SDK"</th><th>"Version"</th><th>"App"</th><th>"OS version"</th><th class="amt">"Customers"</th><th>"Last seen"</th></tr></thead>
                                    <tbody>
                                        {groups_for_builds.into_iter().flat_map(|group| group.builds.into_iter().map({
                                            let names = names_for_builds.clone();
                                            move |build| {
                                            let names = names.clone();
                                            let native = (!build.platform_flavor.eq_ignore_ascii_case("native")).then(|| build.sdk_version.clone());
                                            let app = build.app_id.as_ref().and_then(|id| names.get(id).cloned()).unwrap_or_else(|| "—".to_string());
                                            view! {
                                                <tr>
                                                    <td class="id">{group.package.clone()}</td>
                                                    <td class="id">{shown_version(&build)}{native.map(|native| view! { <span class="subtle">" (native "{native}")"</span> })}</td>
                                                    <td>{app}</td>
                                                    <td class="subtle">{build.platform_version.clone().unwrap_or_else(|| "—".to_string())}</td>
                                                    <td class="amt">{format!("{:.0}", build.customers_30d)}</td>
                                                    <td class="subtle">{fmt::ago(build.last_seen_at, js_sys::Date::now())}</td>
                                                </tr>
                                            }
                                        }})).collect_view()}
                                    </tbody>
                                </table>
                            </div>
                        </crate::pages::setup_ui::Disclosure>
                    </>
                }.into_any()
            }}
        </section>
    }
}
