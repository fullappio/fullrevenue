//! Product editor (/projects/:id/product-catalog/product-editor), ported from
//! `ProductEditor.tsx`: the three steps, the store/app picker, the Products and Files tabs, the CSV
//! download and upload, the server's review of a file (errors, warnings, diff and summary), the
//! subscriber-price option and the commit/retry/discard actions. The app and the open file live in
//! the URL (`?app=…&edit=…`), like React.

use std::collections::{HashMap, HashSet};

use leptos::prelude::*;
use leptos_router::hooks::{use_navigate, use_params_map, use_query_map};
use leptos_router::NavigateOptions;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::spawn_local;

use crate::api;
use crate::components::icons::Icon;
use crate::components::ui::{EmptyState, PageHead, Tag};
use crate::fmt;
use crate::pages::catalog::{
    catalog_crumbs, duration_label, list_all, load_error, loading_rows, price_label, store_status,
    type_label, v2, App, AppName, Page, StoreListing, StorePrices,
};
use crate::pages::lifecycle_ui::{Segmented, Tabs};
use crate::pages::settings_ui::ConfirmDialog;
use crate::pages::shell::Shell;
use crate::session::Session;

const PRICE_STORES: [&str; 3] = ["app_store", "mac_app_store", "play_store"];
const MAX_BYTES: f64 = 1_000_000.0;

fn store_of(app: &App) -> &'static str {
    if app.kind == "play_store" {
        "play_store"
    } else {
        "app_store"
    }
}

fn store_name(app: &App) -> &'static str {
    if app.kind == "play_store" {
        "Google Play"
    } else {
        "App Store Connect"
    }
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
struct EditIssue {
    #[serde(default)]
    line: Option<i64>,
    #[serde(default)]
    message: String,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
#[allow(dead_code)]
struct EditSummary {
    #[serde(default)]
    price_changes: f64,
    #[serde(default)]
    new_products: f64,
    #[serde(default)]
    new_product_prices: f64,
    #[serde(default)]
    unchanged: f64,
    #[serde(default)]
    products: f64,
    #[serde(default)]
    rows: f64,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
struct EditOptions {
    #[serde(default)]
    preserve_current_price: Option<bool>,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
#[allow(dead_code)]
struct EditResults {
    #[serde(default)]
    pending: f64,
    #[serde(default)]
    succeeded: f64,
    #[serde(default)]
    failed: f64,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
struct EditNewProduct {
    #[serde(default, rename = "type")]
    kind: String,
    #[serde(default)]
    duration: Option<String>,
    #[serde(default)]
    display_name: String,
    #[serde(default)]
    group: Option<String>,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
#[allow(dead_code)]
struct EditRow {
    #[serde(default)]
    idx: i64,
    #[serde(default)]
    kind: String,
    #[serde(default)]
    line: Option<i64>,
    #[serde(default)]
    store_identifier: String,
    #[serde(default)]
    territory: String,
    #[serde(default)]
    currency: String,
    #[serde(default)]
    old_amount_micros: Option<f64>,
    #[serde(default)]
    new_amount_micros: f64,
    #[serde(default)]
    change_percent: Option<f64>,
    #[serde(default)]
    product: Option<EditNewProduct>,
    #[serde(default)]
    status: String,
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    attempts: f64,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
#[allow(dead_code)]
struct Edit {
    #[serde(default)]
    id: String,
    #[serde(default)]
    app_id: String,
    #[serde(default)]
    store: String,
    #[serde(default)]
    status: String,
    #[serde(default)]
    file_name: String,
    #[serde(default)]
    created_at: f64,
    #[serde(default)]
    committed_at: Option<f64>,
    #[serde(default)]
    created_by_email: Option<String>,
    #[serde(default)]
    errors: Vec<EditIssue>,
    #[serde(default)]
    warnings: Vec<EditIssue>,
    #[serde(default)]
    summary: EditSummary,
    #[serde(default)]
    options: EditOptions,
    #[serde(default)]
    results: Option<EditResults>,
    #[serde(default)]
    rows: Vec<EditRow>,
}

fn status_tag(status: &str) -> (String, &'static str) {
    match status {
        "invalid" => ("Has errors".to_string(), "down"),
        "ready" => ("Ready to commit".to_string(), "info"),
        "committing" => ("Committing".to_string(), "gold"),
        "committed" => ("Committed".to_string(), "up"),
        "partially_committed" => ("Partly committed".to_string(), "down"),
        "failed" => ("Failed".to_string(), "down"),
        other => (other.to_string(), "muted"),
    }
}

fn money(micros: Option<f64>, currency: &str) -> String {
    match micros {
        Some(amount) => price_label(amount, currency),
        None => "—".to_string(),
    }
}

#[component]
pub fn ProductEditorPage() -> impl IntoView {
    let params = use_params_map();
    let project = move || params.read().get("id").unwrap_or_default();
    view! { <ProductEditor project_id=Signal::derive(project) /> }
}

#[component]
fn ProductEditor(project_id: Signal<String>) -> impl IntoView {
    let session = expect_context::<Session>();
    let query = use_query_map();
    let navigate = use_navigate();
    let apps = RwSignal::new(None::<Vec<App>>);
    let prices = RwSignal::new(None::<StorePrices>);
    let error = RwSignal::new(None::<String>);
    let files = RwSignal::new(Vec::<Edit>::new());
    let tab = RwSignal::new("products".to_string());
    let reload = RwSignal::new(0_u32);

    let project_for_load = project_id;
    Effect::new(move |_| {
        let _ = reload.get();
        let project = project_for_load.get();
        if project.is_empty() {
            return;
        }
        let project_apps = project.clone();
        spawn_local(async move {
            match list_all::<App>(&format!("{}/apps", v2(&project_apps))).await {
                Ok(list) => apps.set(Some(list)),
                Err(failure) => error.set(Some(failure.message)),
            }
        });
        let project_prices = project.clone();
        spawn_local(async move {
            if let Ok(answer) =
                api::get::<StorePrices>(&format!("{}/store_prices", v2(&project_prices))).await
            {
                prices.set(Some(answer));
            }
        });
        let project_files = project;
        spawn_local(async move {
            if let Ok(page) =
                api::get::<Page<Edit>>(&format!("{}/product_edits?limit=100", v2(&project_files)))
                    .await
            {
                files.set(page.items);
            }
        });
    });

    let project_for_shell = project_id.get_untracked();
    let crumbs = catalog_crumbs(
        &project_for_shell,
        "Products",
        Some("products"),
        Some("Product editor".to_string()),
    );
    let project_for_role = project_for_shell.clone();
    let can_edit = move || {
        session
            .me
            .get()
            .and_then(|me| {
                me.projects
                    .into_iter()
                    .find(|project| project.id == project_for_role)
                    .map(|project| project.role != "viewer")
            })
            .unwrap_or(true)
    };
    let project_for_picker = project_for_shell.clone();
    let navigate_for_picker = navigate.clone();
    view! {
        <Shell title="Product editor" project_id=project_for_shell crumbs=crumbs>
            <div class="page pe">
                <PageHead
                    title="Product editor"
                    sub="Update prices or create new products for the App Store and Play Store."
                    actions=view! { <Tag tone="gold">"Beta"</Tag> }.into_any()
                />
                {(!can_edit()).then(|| view! {
                    <div class="banner" role="note"><Icon name="eye" /><span>"You can download product files and read past ones. Only admins and developers can upload and commit changes to the stores."</span></div>
                })}
                {move || error.get().map(|message| load_error(message, Callback::new(move |_| reload.update(|value| *value += 1))))}
                {move || (apps.get().is_none() && error.get().is_none()).then(|| loading_rows(4, "Loading apps"))}
                {move || apps.get().map(|apps_now| {
                    let editable = apps_now.iter().filter(|app| PRICE_STORES.contains(&app.kind.as_str())).cloned().collect::<Vec<_>>();
                    if editable.is_empty() {
                        return view! {
                            <EmptyState
                                title="Add an App Store or Google Play app"
                                text="The product editor changes prices in App Store Connect and Google Play. Add one of those apps with its store key first."
                                action=view! { <a class="btn btn-dark" href=format!("/projects/{project_for_picker}/apps")><Icon name="plus" />"Add an app"</a> }.into_any()
                            />
                        }.into_any();
                    }
                    let requested = query.with(|query| query.get("app"));
                    let app = requested
                        .as_ref()
                        .and_then(|id| editable.iter().find(|app| &app.id == id).cloned())
                        .or_else(|| editable.first().cloned());
                    let Some(app) = app else {
                        let navigate = navigate_for_picker.clone();
                        return view! {
                            <EmptyState title="App not found" text="It may have been deleted." action=view! { <button type="button" class="btn btn-line" on:click=move |_| navigate("/", NavigateOptions::default())>"Choose another app"</button> }.into_any() />
                        }.into_any();
                    };
                    let store = store_of(&app);
                    let stores = ["app_store", "play_store"].iter().filter(|store| editable.iter().any(|app| store_of(app) == **store)).copied().collect::<Vec<_>>();
                    let same_store = editable.iter().filter(|candidate| store_of(candidate) == store).cloned().collect::<Vec<_>>();
                    let navigate_for_store = navigate_for_picker.clone();
                    let navigate_for_app = navigate_for_picker.clone();
                    let app_for_products = app.clone();
                    let app_id_for_query = app.id.clone();
                    let sync = prices.get().and_then(|prices| prices.apps.into_iter().find(|sync| sync.app_id == app.id));
                    let listings = prices.get().map(|prices| prices.items.into_iter().filter(|listing| listing.app_id == app.id).collect::<Vec<_>>()).unwrap_or_default();
                    let files_now = files.get();
                    let project_for_products = project_for_picker.clone();
                    let can_edit_now = can_edit();
                    let edit_id = query.with(|query| query.get("edit"));
                    let project_for_edit = project_for_picker.clone();
                    let app_for_edit = app.clone();
                    let listings_for_edit = listings.clone();
                    let navigate_for_edit = navigate_for_picker.clone();
                    let app_id_for_edit = app.id.clone();
                    let navigate_for_files = navigate_for_picker.clone();
                    view! {
                        <>
                            {match edit_id {
                                Some(edit_id) => view! {
                                    <EditView
                                        project_id=project_for_edit.clone()
                                        app=app_for_edit.clone()
                                        edit_id=edit_id
                                        can_edit=can_edit_now
                                        listings=listings_for_edit.clone()
                                        on_back=Callback::new({
                                            let navigate = navigate_for_edit.clone();
                                            let app = app_id_for_edit.clone();
                                            move |_| navigate(
                                                &format!("?app={}", crate::fmt::encode_uri_component(&app)),
                                                NavigateOptions::default(),
                                            )
                                        })
                                        on_changed=Callback::new(move |_| reload.update(|value| *value += 1))
                                    />
                                }.into_any(),
                                None => view! {
                                    <>
                                        <Steps at=1 />
                                        <div class="pe-pick">
                                            <Segmented
                                                label="Store".to_string()
                                                value=Signal::derive(move || store.to_string())
                                                options=stores.iter().map(|store| (store.to_string(), if *store == "app_store" { "App Store".to_string() } else { "Play Store".to_string() })).collect()
                                                on_change=Callback::new(move |value: String| {
                                                    if let Some(app) = editable.iter().find(|app| store_of(app) == value) {
                                                        navigate_for_store(
                                                            &format!("?app={}", crate::fmt::encode_uri_component(&app.id)),
                                                            NavigateOptions::default(),
                                                        );
                                                    }
                                                })
                                            />
                                            {if same_store.len() > 1 {
                                                view! {
                                                    <label class="pe-app"><span class="sr">"App"</span>
                                                        <select class="select" aria-label="App" prop:value=move || app.id.clone() on:change=move |event| {
                                                            let value = event_target_value(&event);
                                                            navigate_for_app(&format!("?app={}", crate::fmt::encode_uri_component(&value)), NavigateOptions::default());
                                                        }>{same_store.iter().map(|app| view! { <option value=app.id.clone()>{app.name.clone()}</option> }).collect_view()}</select>
                                                    </label>
                                                }.into_any()
                                            } else {
                                                view! { <AppName app=app.clone() sub=true /> }.into_any()
                                            }}
                                        </div>
                                        <Tabs
                                            label="Product editor".to_string()
                                            id_base="pe".to_string()
                                            value=Signal::derive(move || tab.get())
                                            tabs=vec![("products".to_string(), "Products".to_string()), ("files".to_string(), if files_now.is_empty() { "Files".to_string() } else { format!("Files {}", files_now.len()) })]
                                            on_change=Callback::new(move |value| tab.set(value))
                                        />
                                        {move || if tab.get() == "products" {
                                            view! {
                                                <ProductsTab
                                                    project_id=project_for_products.clone()
                                                    app=app_for_products.clone()
                                                    sync=sync.clone()
                                                    listings=listings.clone()
                                                    loading=prices.get().is_none()
                                                    can_edit=can_edit_now
                                                    on_uploaded=Callback::new({
                                                        let navigate = navigate_for_files.clone();
                                                        let app = app_id_for_query.clone();
                                                        move |id: String| navigate(
                                                            &format!("?app={}&edit={}", crate::fmt::encode_uri_component(&app), crate::fmt::encode_uri_component(&id)),
                                                            NavigateOptions::default(),
                                                        )
                                                    })
                                                />
                                            }.into_any()
                                        } else {
                                            view! {
                                                <FilesTab
                                                    files=files_now.clone()
                                                    on_open=Callback::new({
                                                        let navigate = navigate_for_files.clone();
                                                        let app = app_id_for_query.clone();
                                                        move |id: String| navigate(
                                                            &format!("?app={}&edit={}", crate::fmt::encode_uri_component(&app), crate::fmt::encode_uri_component(&id)),
                                                            NavigateOptions::default(),
                                                        )
                                                    })
                                                />
                                            }.into_any()
                                        }}
                                    </>
                                }.into_any(),
                            }}
                        </>
                    }.into_any()
                })}
            </div>
        </Shell>
    }
}

#[component]
fn Steps(at: i32) -> impl IntoView {
    let names = ["Update product file", "Review changes", "Commit to store"];
    view! {
        <ol class="pe-steps" aria-label="Steps">
            {names.iter().enumerate().map(|(index, name)| {
                let number = index as i32 + 1;
                let class = if number == at { "on" } else if number < at { "done" } else { "" };
                view! {
                    <li class=class aria-current=if number == at { Some("step") } else { None }>
                        <span class="n">
                            {if number < at { view! { <Icon name="check" /> }.into_any() } else { view! { {number} }.into_any() }}
                        </span><span>{*name}</span>
                    </li>
                }
            }).collect_view()}
        </ol>
    }
}

fn trigger_download(url: &str) {
    if let Some(window) = web_sys::window() {
        if let Some(document) = window.document() {
            if let Ok(anchor) = document.create_element("a") {
                if let Ok(anchor) = anchor.dyn_into::<web_sys::HtmlAnchorElement>() {
                    anchor.set_href(url);
                    anchor.set_download("");
                    if let Some(body) = document.body() {
                        let _ = body.append_child(&anchor);
                    }
                    anchor.click();
                    anchor.remove();
                }
            }
        }
    }
}

#[component]
fn ProductsTab(
    project_id: String,
    app: App,
    sync: Option<crate::pages::catalog::PriceSync>,
    listings: Vec<StoreListing>,
    loading: bool,
    can_edit: bool,
    on_uploaded: Callback<String>,
) -> impl IntoView {
    let play = app.kind == "play_store";
    let store = store_name(&app);
    if let Some(sync) = sync.as_ref() {
        if !sync.can_read_prices {
            return view! {
                <div class="banner warn pe-cant" role="alert" data-testid="pe-no-key">
                    <Icon name="warn" />
                    <div><b>"FullRevenue cannot read or change this app's prices yet."</b><p>{sync.reason.clone().unwrap_or_default()}</p>
                        <a class="btn btn-line" href=format!("/projects/{project_id}/apps/{}", app.id)>"Open app settings"</a></div>
                </div>
            }.into_any();
        }
    }
    let selected = RwSignal::new(HashSet::<String>::new());
    let busy = RwSignal::new(None::<&'static str>);
    let upload_error = RwSignal::new(None::<String>);
    let items = {
        let mut list = listings;
        list.sort_by(|a, b| {
            b.editable
                .cmp(&a.editable)
                .then(a.store_identifier.cmp(&b.store_identifier))
        });
        list
    };
    let choosable = items
        .iter()
        .filter(|item| item.editable)
        .cloned()
        .collect::<Vec<_>>();
    let choosable = StoredValue::new(choosable);
    let all_on = Memo::new(move |_| {
        let chosen = selected.get();
        choosable.with_value(|list| {
            !list.is_empty()
                && list
                    .iter()
                    .all(|item| chosen.contains(&item.store_identifier))
        })
    });
    let picked = Memo::new(move |_| {
        let chosen = selected.get();
        choosable.with_value(|list| {
            list.iter()
                .filter(|item| chosen.contains(&item.store_identifier))
                .count()
        })
    });
    let download = {
        let project = project_id.clone();
        let app_id = app.id.clone();
        Callback::new(move |()| {
            if busy.get_untracked().is_some() {
                return;
            }
            busy.set(Some("download"));
            let ids = choosable.with_value(|list| {
                list.iter()
                    .filter(|item| selected.get_untracked().contains(&item.store_identifier))
                    .map(|item| item.store_identifier.clone())
                    .collect::<Vec<_>>()
            });
            let url = format!(
                "{}/apps/{}/store_products/export.csv?store_identifiers={}",
                v2(&project),
                crate::fmt::encode_uri_component(&app_id),
                crate::fmt::encode_uri_component(&ids.join(","))
            );
            trigger_download(&url);
            busy.set(None);
        })
    };
    let project_for_upload = project_id.clone();
    let app_for_upload = app.clone();
    let upload = Callback::new(move |file: Option<web_sys::File>| {
        let Some(file) = file else {
            return;
        };
        if busy.get_untracked().is_some() {
            return;
        }
        if file.size() > MAX_BYTES {
            upload_error.set(Some(format!(
                "{} is {:.1} MB; upload at most 1 MB at a time.",
                file.name(),
                file.size() / 1_000_000.0
            )));
            return;
        }
        let name = file.name();
        if !(name.to_lowercase().ends_with(".csv") || name.to_lowercase().ends_with(".txt")) {
            upload_error.set(Some(format!(
                "{name} is not a CSV file. Upload the .csv you downloaded and edited."
            )));
            return;
        }
        busy.set(Some("upload"));
        upload_error.set(None);
        let Ok(reader) = web_sys::FileReader::new() else {
            busy.set(None);
            return;
        };
        let project = project_for_upload.clone();
        let app_id = app_for_upload.id.clone();
        let reader_for_load = reader.clone();
        let onload = wasm_bindgen::closure::Closure::wrap(Box::new(move |_: web_sys::Event| {
            let csv = reader_for_load
                .result()
                .ok()
                .and_then(|value| value.as_string())
                .unwrap_or_default();
            let project = project.clone();
            let app_id = app_id.clone();
            let name = name.clone();
            spawn_local(async move {
                let body = serde_json::json!({ "app_id": app_id, "file_name": name, "csv": csv });
                match api::post::<Edit, _>(&format!("{}/product_edits", v2(&project)), &body).await
                {
                    Ok(edit) => on_uploaded.run(edit.id),
                    Err(failure) => {
                        upload_error.set(Some(failure.message));
                        busy.set(None);
                    }
                }
            });
        }) as Box<dyn FnMut(_)>);
        reader.set_onload(Some(onload.as_ref().unchecked_ref()));
        onload.forget();
        let _ = reader.read_as_text(&file);
    });
    let items_for_rows = items.clone();
    view! {
        <div class="pe-products">
            <div class="pe-bar">
                <b data-testid="pe-count">
                    {move || if choosable.with_value(|list| list.is_empty()) {
                        "No products to select".to_string()
                    } else {
                        format!("{} selected of {} products", picked.get(), choosable.with_value(|list| list.len()))
                    }}
                </b>
                <span class="grow"></span>
                <button type="button" class="btn btn-dark" disabled=move || picked.get() == 0 || busy.get().is_some() on:click=move |_| download.run(())>
                    <Icon name="download" />
                    {move || if busy.get() == Some("download") { "Preparing…" } else { "Download .csv" }}
                </button>
            </div>
            <div class="panel pe-src">
                <div class="cat-pricesrc">{format!("Prices and status from {store}")}</div>
                {play.then(|| view! {
                    <div class="pb cat-note" data-testid="pe-play-note"><Icon name="warn" />"Play Store one-time purchases aren't supported yet. Their prices are shown but cannot be selected."</div>
                })}
            </div>
            {if loading {
                loading_rows(4, "Loading products")
            } else if items_for_rows.is_empty() {
                view! {
                    <div class="panel"><div class="pb cat-note">{format!("{store} has no products for this app yet. Add a row with action create to the CSV to make one.")}</div></div>
                }.into_any()
            } else {
                let rows = items_for_rows.iter().map(|item| {
                    let identifier = item.store_identifier.clone();
                    let identifier_for_check = identifier.clone();
                    let identifier_for_click = identifier.clone();
                    let chosen = selected.get().contains(&identifier);
                    let label = item.display_name.clone().unwrap_or_else(|| identifier.clone());
                    let price = match item.price.as_ref() {
                        Some(price) => format!(
                            "{}{}",
                            price_label(price.amount_micros, &price.currency),
                            price
                                .territory
                                .as_deref()
                                .filter(|territory| !territory.is_empty())
                                .map(|territory| format!(" {territory}"))
                                .unwrap_or_default()
                        ),
                        None => "No price".to_string(),
                    };
                    let status = store_status(item.status.as_deref());
                    let off = !item.editable;
                    view! {
                        <tr class=if off { "pe-off" } else { "" } on:click=move |_| {
                            if !off {
                                selected.update(|selected| {
                                    if selected.contains(&identifier_for_click) {
                                        selected.remove(&identifier_for_click);
                                    } else {
                                        selected.insert(identifier_for_click.clone());
                                    }
                                });
                            }
                        }>
                            <td><input type="checkbox" aria-label=format!("Select {identifier}") prop:checked=chosen disabled=off on:change=move |event| {
                                let value = event_target_checked(&event);
                                selected.update(|selected| {
                                    if value { selected.insert(identifier_for_check.clone()); } else { selected.remove(&identifier_for_check); }
                                });
                            } on:click=move |event| event.stop_propagation() /></td>
                            <td><span class="cat-cell"><span class="cat-t">{label}</span><span class="cat-s">{item.store_identifier.clone()}</span></span></td>
                            <td class="cat-hide-sm"><span class=if off { "pe-off" } else { "" }>{type_label(&item.kind)}{item.duration.as_ref().map(|duration| format!(" · {}", duration_label(Some(duration))))}</span></td>
                            <td><span class="mono"><span class=if off { "pe-off" } else { "" }>{price}</span></span></td>
                            <td class="num cat-hide-sm">{item.prices.len()}</td>
                            <td class="cat-hide-sm pe-w-stat">{match status {
                                Some((label, tone)) => view! { <Tag tone=tone>{label}</Tag> }.into_any(),
                                None => view! { "—" }.into_any(),
                            }}</td>
                        </tr>
                    }
                }).collect_view();
                view! {
                    <div class="pe-table">
                        <div class="panel tbl"><table>
                            <thead><tr>
                                <th><input type="checkbox" aria-label="Select all products" prop:checked=all_on.get() disabled=choosable.with_value(|list| list.is_empty()) on:change=move |_| {
                                    selected.update(|selected| {
                                        if all_on.get() {
                                            selected.clear();
                                        } else {
                                            choosable.with_value(|list| {
                                                for item in list { selected.insert(item.store_identifier.clone()); }
                                            });
                                        }
                                    });
                                } /></th>
                                <th>"Product"</th><th class="cat-hide-sm">"Type"</th><th>"Price"</th><th class="amt cat-hide-sm">"Territories"</th><th class="cat-hide-sm pe-w-stat">"Status"</th>
                            </tr></thead>
                            <tbody>{rows}</tbody>
                        </table></div>
                    </div>
                }.into_any()
            }}
            <section class="pe-upload" aria-label="Upload a product file">
                <h2>"Upload the edited file"</h2>
                <p class="cat-lead">
                    "Change the "<code>"price"</code>" column, or add rows with "<code>"action"</code>" set to "<code>"create"</code>" for new products. Territories use "{if play { "Google Play's two-letter region codes (US, GB)" } else { "App Store Connect's three-letter codes (USA, GBR)" }}". "
                    <a class="cat-lnk" href="https://github.com/fullappio/fullrevenue/blob/main/apps/site-rust/static/docs/guides/product-editor.md" target="_blank" rel="noreferrer">"CSV format"</a>
                </p>
                {if can_edit {
                    let busy_upload = move || busy.get() == Some("upload");
                    view! {
                        <div class="drop" data-testid="pe-drop">
                            <Icon name="docs" />
                            <span>{move || if busy_upload() { format!("Reading {store} and checking the file…") } else { "Drop the .csv here, or choose it. Nothing changes in the store until you review and commit.".to_string() }}</span>
                            <label for="pe-file" class="btn btn-line">"Choose file"</label>
                            <input id="pe-file" class="sr" type="file" accept=".csv,text/csv" on:change=move |event| {
                                let file = event.target()
                                    .and_then(|target| target.dyn_into::<web_sys::HtmlInputElement>().ok())
                                    .and_then(|input| input.files())
                                    .and_then(|files| files.get(0));
                                upload.run(file);
                                if let Some(target) = event.target().and_then(|target| target.dyn_into::<web_sys::HtmlInputElement>().ok()) {
                                    target.set_value("");
                                }
                            } />
                            {move || upload_error.get().map(|message| view! { <span class="err" role="alert">{message}</span> })}
                        </div>
                    }.into_any()
                } else {
                    view! { <p class="cat-note">"Only admins and developers can upload product files."</p> }.into_any()
                }}
            </section>
        </div>
    }.into_any()
}

#[component]
fn FilesTab(files: Vec<Edit>, on_open: Callback<String>) -> impl IntoView {
    if files.is_empty() {
        return view! {
            <div class="panel"><div class="pb cat-note">"No files uploaded for this app yet. Download a CSV on the Products tab, change it, and upload it."</div></div>
        }.into_any();
    }
    view! {
        <div class="pe-files">
            <div class="panel tbl"><table>
                <thead><tr><th>"File"</th><th class="cat-hide-sm">"Uploaded"</th><th>"Status"</th><th class="amt cat-hide-sm">"Changes"</th><th class="amt cat-hide-sm">"Results"</th></tr></thead>
                <tbody>{files.into_iter().map(|file| {
                    let (label, tone) = status_tag(&file.status);
                    let id = file.id.clone();
                    let changes = if file.status == "invalid" {
                        format!("{} {}", file.errors.len(), if file.errors.len() == 1 { "error" } else { "errors" })
                    } else {
                        fmt::int(file.summary.price_changes + file.summary.new_product_prices)
                    };
                    let results = file.results.clone().map(|results| {
                        if results.succeeded > 0.0 || results.failed > 0.0 {
                            format!("{} ok{}", results.succeeded, if results.failed > 0.0 { format!(" · {} failed", results.failed) } else { String::new() })
                        } else {
                            "—".to_string()
                        }
                    }).unwrap_or_else(|| "—".to_string());
                    view! {
                        <tr class="row" on:click=move |_| on_open.run(id.clone())>
                            <td><span class="cat-cell"><span class="cat-lnk cat-t">{file.file_name.clone()}</span><span class="cat-s">{file.id.clone()}</span></span></td>
                            <td class="cat-hide-sm"><span class="cat-cell"><span>{fmt::date_time(file.created_at)}</span><span class="cat-s">{file.created_by_email.clone().unwrap_or_else(|| "API key".to_string())}</span></span></td>
                            <td><Tag tone=tone>{label}</Tag></td>
                            <td class="num cat-hide-sm">{changes}</td>
                            <td class="num cat-hide-sm">{results}</td>
                        </tr>
                    }
                }).collect_view()}</tbody>
            </table></div>
        </div>
    }.into_any()
}

#[component]
fn EditView(
    project_id: String,
    app: App,
    edit_id: String,
    can_edit: bool,
    listings: Vec<StoreListing>,
    on_back: Callback<()>,
    on_changed: Callback<()>,
) -> impl IntoView {
    let edit = RwSignal::new(None::<Edit>);
    let error = RwSignal::new(None::<String>);
    let running = RwSignal::new(false);
    let confirm = RwSignal::new(false);
    let discard = RwSignal::new(false);
    let preserve_shown = RwSignal::new(None::<bool>);
    let reload = RwSignal::new(0_u32);
    let store = store_name(&app);
    let project_for_load = project_id.clone();
    let edit_for_load = edit_id.clone();
    Effect::new(move |_| {
        let _ = reload.get();
        let project = project_for_load.clone();
        let id = edit_for_load.clone();
        spawn_local(async move {
            match api::get::<Edit>(&format!(
                "{}/product_edits/{}",
                v2(&project),
                crate::fmt::encode_uri_component(&id)
            ))
            .await
            {
                Ok(answer) => edit.set(Some(answer)),
                Err(failure) => error.set(Some(failure.message)),
            }
        });
    });
    let project_for_run = project_id.clone();
    let edit_for_run = edit_id.clone();
    let run = Callback::new(move |action: &'static str| {
        if running.get_untracked() {
            return;
        }
        running.set(true);
        let project = project_for_run.clone();
        let id = edit_for_run.clone();
        spawn_local(async move {
            let mut result = api::post::<Edit, _>(
                &format!(
                    "{}/product_edits/{}/actions/{action}",
                    v2(&project),
                    crate::fmt::encode_uri_component(&id)
                ),
                &serde_json::json!({}),
            )
            .await;
            for _ in 0..50 {
                match &result {
                    Ok(answer) if answer.status == "committing" => {
                        result = api::post::<Edit, _>(
                            &format!(
                                "{}/product_edits/{}/actions/commit",
                                v2(&project),
                                crate::fmt::encode_uri_component(&id)
                            ),
                            &serde_json::json!({}),
                        )
                        .await;
                    }
                    _ => break,
                }
            }
            match result {
                Ok(answer) => edit.set(Some(answer)),
                Err(failure) => error.set(Some(failure.message)),
            }
            running.set(false);
            reload.update(|value| *value += 1);
            on_changed.run(());
        });
    });
    let resumed = RwSignal::new(false);
    Effect::new(move |_| {
        if let Some(current) = edit.get() {
            if current.status == "committing"
                && can_edit
                && !running.get_untracked()
                && !resumed.get_untracked()
            {
                resumed.set(true);
                run.run("commit");
            }
        }
    });
    let project_for_preserve = project_id.clone();
    let edit_for_preserve = edit_id.clone();
    let preserve = Callback::new(move |value: bool| {
        preserve_shown.set(Some(value));
        let project = project_for_preserve.clone();
        let id = edit_for_preserve.clone();
        spawn_local(async move {
            match api::post::<Edit, _>(
                &format!(
                    "{}/product_edits/{}",
                    v2(&project),
                    crate::fmt::encode_uri_component(&id)
                ),
                &serde_json::json!({ "preserve_current_price": value }),
            )
            .await
            {
                Ok(answer) => edit.set(Some(answer)),
                Err(failure) => error.set(Some(failure.message)),
            }
            preserve_shown.set(None);
        });
    });
    let project_for_discard = project_id.clone();
    let edit_for_discard = edit_id.clone();
    let do_discard = Callback::new(move |()| {
        let project = project_for_discard.clone();
        let id = edit_for_discard.clone();
        spawn_local(async move {
            let _ = api::delete::<serde_json::Value>(&format!(
                "{}/product_edits/{}",
                v2(&project),
                crate::fmt::encode_uri_component(&id)
            ))
            .await;
            discard.set(false);
            on_back.run(());
        });
    });
    let _ = on_changed;
    view! {
        <>
            {move || error.get().map(|message| load_error(message, Callback::new(move |_| reload.update(|value| *value += 1))))}
            {move || match edit.get() {
                None => view! { <><Steps at=2 />{loading_rows(5, "Loading the file")}</> }.into_any(),
                Some(edit) => {
                    let app_name = app.name.clone();
                    let price_changes = edit.summary.price_changes;
                    let new_products = edit.summary.new_products;
                    let file_name_for_discard = edit.file_name.clone();
                    let app_name_store = StoredValue::new(app_name.clone());
                    let file_name_store = StoredValue::new(file_name_for_discard.clone());
                    let (label, tone) = status_tag(&edit.status);
                    let reviewing = edit.status == "ready" || edit.status == "invalid";
                    let steps = if reviewing { 2 } else { 3 };
                    let rows = edit.rows.clone();
                    let type_of = |identifier: &str| listings.iter().find(|item| item.store_identifier == identifier).map(|item| item.kind.clone()).unwrap_or_else(|| "subscription".to_string());
                    let has_sub_changes = store_of(&app) == "app_store" && rows.iter().any(|row| row.kind == "price_change" && type_of(&row.store_identifier) == "subscription");
                    let preserve_value = preserve_shown.get().or(edit.options.preserve_current_price).unwrap_or(true);
                    let committable = rows.len();
                    let failed_rows = edit.results.as_ref().map(|results| results.failed).unwrap_or_else(|| rows.iter().filter(|row| row.status == "failed").count() as f64);
                    let summary_tiles = [
                        ("Price changes", edit.summary.price_changes),
                        ("New products", edit.summary.new_products),
                        ("Unchanged rows", edit.summary.unchanged),
                        ("Products", edit.summary.products),
                    ];
                    let groups = {
                        let mut order = Vec::<String>::new();
                        let mut map = HashMap::<String, Vec<EditRow>>::new();
                        for row in rows.clone() {
                            if !map.contains_key(&row.store_identifier) {
                                order.push(row.store_identifier.clone());
                            }
                            map.entry(row.store_identifier.clone()).or_default().push(row);
                        }
                        order.into_iter().map(|id| (id.clone(), map.remove(&id).unwrap_or_default())).collect::<Vec<_>>()
                    };
                    view! {
                        <>
                            <Steps at=steps />
                            <div class="pe-filehead">
                                <span class="cat-cell"><b class="cat-t">{edit.file_name.clone()}</b><span class="cat-s">"Uploaded "{fmt::date_time(edit.created_at)}{edit.created_by_email.clone().map(|email| format!(" by {email}")).unwrap_or_default()}" · "{app_name.clone()}</span></span>
                                <span data-testid="pe-status"><Tag tone=tone>{label}</Tag></span>
                            </div>
                            {if edit.status == "ready" {
                                view! {
                                    <div class="pe-summary" data-testid="pe-summary">
                                        {summary_tiles.iter().map(|(key, value)| view! {
                                            <div><span class="k">{*key}</span><span class="v">{fmt::int(*value)}</span></div>
                                        }).collect_view()}
                                    </div>
                                }.into_any()
                            } else { ().into_any() }}
                            {if edit.status == "invalid" {
                                view! {
                                    <div class="banner err pe-errors" role="alert" data-testid="pe-errors">
                                        <Icon name="warn" />
                                        <div>
                                            <b>{if edit.errors.len() == 1 { "The file has 1 problem. Nothing was changed. Fix it and upload the file again.".to_string() } else { format!("The file has {} problems. Nothing was changed. Fix them and upload the file again.", edit.errors.len()) }}</b>
                                            <ul>{edit.errors.iter().map(|issue| view! { <li>{issue.line.map(|line| format!("Line {line}: "))}{issue.message.clone()}</li> }).collect_view()}</ul>
                                        </div>
                                    </div>
                                }.into_any()
                            } else { ().into_any() }}
                            {(!edit.warnings.is_empty() && reviewing).then(|| view! {
                                <details class="pe-warn" open=edit.warnings.len() <= 5>
                                    <summary>{if edit.warnings.len() == 1 { "1 note to check".to_string() } else { format!("{} notes to check", edit.warnings.len()) }}</summary>
                                    <ul>{edit.warnings.iter().map(|issue| view! { <li>{issue.line.map(|line| format!("Line {line}: "))}{issue.message.clone()}</li> }).collect_view()}</ul>
                                </details>
                            })}
                            {if edit.status != "invalid" && !groups.is_empty() {
                                let results_shown = !reviewing;
                                view! {
                                    <div class="pe-diff" data-testid="pe-diff">
                                        {groups.into_iter().map(|(identifier, rows)| {
                                            let new_product = rows.first().and_then(|row| row.product.clone());
                                            let ok = rows.iter().filter(|row| row.status == "succeeded").count();
                                            let bad = rows.iter().filter(|row| row.status == "failed").count();
                                            view! {
                                                <section class="panel" aria-label=format!("Changes to {identifier}")>
                                                    <div class="ph">
                                                        <span class="cat-cell"><b class="cat-t mono">{identifier.clone()}</b>{new_product.map(|product| view! {
                                                            <span class="cat-s">"New "{type_label(&product.kind).to_lowercase()}{product.duration.as_ref().map(|duration| format!(" · {}", duration_label(Some(duration))))}{product.group.as_ref().map(|group| format!(" · group {group}"))}" · “"{product.display_name.clone()}"”"</span>
                                                        })}</span>
                                                        <span class="hrow">{rows.first().and_then(|row| row.product.as_ref()).map(|_| view! { <Tag tone="info">"New product"</Tag> })}{results_shown.then(|| view! {
                                                            <span class="cat-note">{ok}" committed"{if bad > 0 { format!(" · {bad} failed") } else { String::new() }}</span>
                                                        })}</span>
                                                    </div>
                                                    <div class="tbl"><table class="pe-difft">
                                                        <thead><tr><th class="pe-w-terr">"Territory"</th><th class="amt cat-hide-sm">"Current"</th><th class="amt">"New"</th><th class="amt cat-hide-sm">"Change"</th>{results_shown.then(|| view! { <th class="pe-w-res">"Result"</th> })}</tr></thead>
                                                        <tbody>{rows.into_iter().map(|row| {
                                                            let old = if row.old_amount_micros.is_none() {
                                                                if row.kind == "new_product" { "—".to_string() } else { "No price".to_string() }
                                                            } else { money(row.old_amount_micros, &row.currency) };
                                                            let change = match row.change_percent {
                                                                None => ("new".to_string(), "subtle"),
                                                                Some(percent) => (format!("{}{}%", if percent > 0.0 { "+" } else { "" }, percent), if percent > 0.0 { "up" } else { "down" }),
                                                            };
                                                            let failed = row.status == "failed";
                                                            view! {
                                                                <tr class=if failed { "pe-failed" } else { "" }>
                                                                    <td class="mono">{row.territory.clone()}" "<span class="subtle">{row.currency.clone()}</span>{row.line.map(|line| view! { <span class="subtle cat-hide-sm">" · line "{line}</span> })}</td>
                                                                    <td class="amt mono subtle cat-hide-sm">{old}</td>
                                                                    <td class="amt mono"><b>{money(Some(row.new_amount_micros), &row.currency)}</b>{row.old_amount_micros.map(|old| view! { <span class="cat-show-sm subtle pe-was">"was "{money(Some(old), &row.currency)}</span> })}</td>
                                                                    <td class=format!("amt mono cat-hide-sm {}", change.1)>{change.0}</td>
                                                                    {results_shown.then(|| view! {
                                                                        <td>{if row.status == "succeeded" { view! { <Tag tone="up">"Committed"</Tag> }.into_any() } else if row.status == "failed" { view! { <span class="pe-res"><Tag tone="down">"Failed"</Tag><span class="pe-msg">{row.error.clone().unwrap_or_default()}</span></span> }.into_any() } else { view! { <Tag>"Pending"</Tag> }.into_any() }}</td>
                                                                    })}
                                                                </tr>
                                                            }
                                                        }).collect_view()}</tbody>
                                                    </table></div>
                                                </section>
                                            }
                                        }).collect_view()}
                                    </div>
                                }.into_any()
                            } else { ().into_any() }}
                            {if edit.status == "ready" && has_sub_changes {
                                view! {
                                    <div class="pe-opt">
                                        <label class="check">
                                            <input type="checkbox" prop:checked=preserve_value disabled=!can_edit || preserve_shown.get().is_some() on:change=move |event| preserve.run(event_target_checked(&event)) />
                                            <span><b>"Keep existing subscribers on their current price"</b><small>"Apple's preserveCurrentPrice. Turn it off to move existing subscribers to the new price; Apple asks them to agree to an increase."</small></span>
                                        </label>
                                    </div>
                                }.into_any()
                            } else { ().into_any() }}
                            {if store_of(&app) == "play_store" && edit.status == "ready" && rows.iter().any(|row| row.kind == "price_change") {
                                view! { <p class="cat-note">"Google Play applies new base plan prices to new subscribers. Existing subscribers keep their price until you migrate them in Play Console."</p> }.into_any()
                            } else { ().into_any() }}
                            <div class="pe-actions">
                                <button type="button" class="btn btn-line" on:click=move |_| on_back.run(())><Icon name="undo" />{if edit.status == "invalid" { "Upload a corrected file" } else if reviewing { "Back" } else { "Back to products" }}</button>
                                {(reviewing && can_edit).then(|| view! {
                                    <button type="button" class="btn btn-ghost" on:click=move |_| discard.set(true)><Icon name="trash" />"Discard file"</button>
                                })}
                                <span class="grow"></span>
                                {(edit.status == "ready" && can_edit).then(|| view! {
                                    <button type="button" class="btn btn-dark" disabled=move || running.get() || preserve_shown.get().is_some() on:click=move |_| confirm.set(true)>
                                        <Icon name="send" />
                                        {format!("Commit {} {} to {}", committable, if committable == 1 { "change" } else { "changes" }, store)}
                                    </button>
                                })}
                                {((edit.status == "partially_committed" || edit.status == "failed") && can_edit).then(|| view! {
                                    <button type="button" class="btn btn-dark" disabled=move || running.get() on:click=move |_| run.run("retry")>
                                        <Icon name="refresh" />
                                        {move || if running.get() { "Retrying…".to_string() } else { format!("Retry {} failed", failed_rows) }}
                                    </button>
                                })}
                                {(edit.status == "committing").then(|| view! {
                                    <span class="cat-note"><Icon name="hourglass" />"Committing to "{store}"…"</span>
                                })}
                            </div>
                            {move || confirm.get().then(|| view! {
                                <ConfirmDialog
                                    title=format!("Commit to {store}?")
                                    confirm_label=format!("Commit {} {}", committable, if committable == 1 { "change" } else { "changes" })
                                    on_close=Callback::new(move |_| confirm.set(false))
                                    on_confirm=Callback::new(move |_| { confirm.set(false); run.run("commit"); })
                                >
                                    <p>"This changes "{fmt::int(price_changes)}" "{if price_changes == 1.0 { "price" } else { "prices" }}{if new_products > 0.0 { format!(" and creates {} {}", fmt::int(new_products), if new_products == 1.0 { "product" } else { "products" }) } else { String::new() }}" in "{store}" for "{app_name_store.get_value()}". Customers see new prices once "{store}" applies them."</p>
                                    <p>"Each change is recorded in the audit log. Rows that fail can be retried."</p>
                                </ConfirmDialog>
                            })}
                            {move || discard.get().then(|| view! {
                                <ConfirmDialog
                                    title="Discard this file?".to_string()
                                    confirm_label="Discard".to_string()
                                    danger=true
                                    on_close=Callback::new(move |_| discard.set(false))
                                    on_confirm=do_discard
                                >
                                    <p>{file_name_store.get_value()}" is removed from the Files tab. Nothing was sent to "{store}"."</p>
                                </ConfirmDialog>
                            })}
                        </>
                    }.into_any()
                }
            }}
        </>
    }
}
