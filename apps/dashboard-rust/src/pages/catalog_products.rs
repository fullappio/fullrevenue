//! Products list, ported from `apps/dashboard/src/pages/catalog/Products.tsx`: grouped by app, the
//! price/name over the store identifier with store status, type, duration, entitlements, created
//! and row actions; the price-source line for stores whose prices are read; the filter, search and
//! empty/loading/error states.

use std::collections::HashMap;

use leptos::prelude::*;
use leptos_router::hooks::{use_navigate, use_params_map};
use leptos_router::NavigateOptions;
use wasm_bindgen_futures::spawn_local;

use crate::api;
use crate::components::icons::Icon;
use crate::components::ui::{Menu, MenuItem, PageHead, Tag};
use crate::fmt;
use crate::pages::catalog::{
    catalog_crumbs, duration_label, list_all, load_error, loading_rows, store_status, type_label,
    v2, App, AppName, CreateWithAiDialog, Entitlement, ImportProductsDialog, NewMenu,
    NewProductDialog, PriceCell, PriceSync, Product, StorePrices,
};
use crate::pages::shell::Shell;

const PRICE_STORES: [&str; 3] = ["app_store", "mac_app_store", "play_store"];
const IMPORT_STORES: [&str; 8] = [
    "app_store",
    "mac_app_store",
    "play_store",
    "stripe",
    "paddle",
    "galaxy",
    "amazon",
    "roku",
];
const NO_CATALOG_API: [&str; 2] = ["amazon", "roku"];

#[component]
pub fn ProductsPage() -> impl IntoView {
    let params = use_params_map();
    view! {
        {move || {
            let id = params.read().get("id").unwrap_or_default();
            view! { <Products project_id=id /> }
        }}
    }
}

#[component]
fn Products(project_id: String) -> impl IntoView {
    let apps = RwSignal::new(None::<Vec<App>>);
    let products = RwSignal::new(None::<Vec<Product>>);
    let entitlements = RwSignal::new(None::<Vec<Entitlement>>);
    let prices = RwSignal::new(None::<StorePrices>);
    let error = RwSignal::new(None::<String>);
    let reload = RwSignal::new(0_u32);
    let filter = RwSignal::new("active");
    let search = RwSignal::new(String::new());
    let goto = RwSignal::new(None::<String>);
    // None: closed. Some(None): the page-head "Import products" dialog (choose an app).
    // Some(Some(app)): that app group's Import, with the app fixed.
    let import_for = RwSignal::new(None::<Option<String>>);
    let new_for = RwSignal::new(None::<Option<String>>);
    let with_ai = RwSignal::new(false);
    let navigate = use_navigate();
    Effect::new(move |_| {
        if let Some(path) = goto.get() {
            navigate(&path, NavigateOptions::default());
        }
    });

    let project = format!("/v2/projects/{project_id}");
    let project_for_shell = project_id.clone();
    let project_for_actions = project_id.clone();
    let project_for_links = project_id.clone();

    Effect::new(move |_| {
        let _ = reload.get();
        let base = project.clone();
        apps.set(None);
        products.set(None);
        entitlements.set(None);
        prices.set(None);
        error.set(None);
        let base_apps = base.clone();
        spawn_local(async move {
            if let Ok(list) = list_all::<App>(&format!("{base_apps}/apps")).await {
                apps.set(Some(list));
            }
        });
        let base_products = base.clone();
        spawn_local(async move {
            match list_all::<Product>(&format!(
                "{base_products}/products?expand=items.indicative_price&expand=items.store_details"
            ))
            .await
            {
                Ok(list) => products.set(Some(list)),
                Err(failure) => error.set(Some(failure.message)),
            }
        });
        let base_entitlements = base.clone();
        spawn_local(async move {
            if let Ok(list) = list_all::<Entitlement>(&format!(
                "{base_entitlements}/entitlements?expand=items.product"
            ))
            .await
            {
                entitlements.set(Some(list));
            }
        });
        let base_prices = base.clone();
        spawn_local(async move {
            if let Ok(answer) =
                api::get::<StorePrices>(&format!("{base_prices}/store_prices")).await
            {
                prices.set(Some(answer));
            }
        });
    });

    let base = format!("/projects/{project_for_links}/product-catalog");
    let actions_for = move |product: &Product| -> Vec<MenuItem> {
        let path = format!("{}/products/{}", v2(&project_for_actions), product.id);
        let active = product.state == "active";
        vec![
            MenuItem::action("Edit", "edit", Callback::new(move |_| {})),
            if active {
                MenuItem::action(
                    "Archive",
                    "archive",
                    Callback::new(move |_| {
                        let path = format!("{path}/actions/archive");
                        spawn_local(async move {
                            if api::post::<serde_json::Value, _>(&path, &serde_json::json!({}))
                                .await
                                .is_ok()
                            {
                                reload.update(|n| *n += 1);
                            }
                        });
                    }),
                )
            } else {
                MenuItem::action(
                    "Unarchive",
                    "refresh",
                    Callback::new(move |_| {
                        let path = format!("{path}/actions/unarchive");
                        spawn_local(async move {
                            if api::post::<serde_json::Value, _>(&path, &serde_json::json!({}))
                                .await
                                .is_ok()
                            {
                                reload.update(|n| *n += 1);
                            }
                        });
                    }),
                )
            },
            MenuItem::separator(),
            MenuItem {
                danger: true,
                ..MenuItem::action("Delete", "trash", Callback::new(|_| ()))
            },
        ]
    };

    let retry = Callback::new(move |_| reload.update(|n| *n += 1));
    let crumbs = catalog_crumbs(&project_id, "Products", None, None);
    let project_for_head = project_id.clone();
    let project_for_empty = project_id.clone();
    let project_for_prices = project_id.clone();
    let project_for_import_dialog = project_id.clone();
    let project_for_new_dialog = project_id.clone();
    let project_for_ai_dialog = project_id.clone();

    let can_edit_store = move || {
        apps.get()
            .map(|list| {
                list.iter()
                    .any(|app| PRICE_STORES.contains(&app.kind.as_str()))
            })
            .unwrap_or(false)
    };
    let can_import = move || {
        apps.get()
            .map(|list| {
                list.iter().any(|app| {
                    IMPORT_STORES.contains(&app.kind.as_str())
                        && !NO_CATALOG_API.contains(&app.kind.as_str())
                })
            })
            .unwrap_or(false)
    };
    let has_apps = move || apps.get().map(|list| !list.is_empty()).unwrap_or(false);

    view! {
        <Shell title="Products" project_id=project_for_shell crumbs=crumbs>
            <div class="page">
                <PageHead
                    title="Products"
                    sub="The in-app purchases you set up in each store. Attach them to entitlements to unlock access, and add them to offerings to sell them."
                    actions=view! {
                        {move || has_apps().then(|| view! {
                            <>
                                {can_edit_store().then(|| view! {
                                    <a class="btn btn-line" href=format!("/projects/{project_for_head}/product-catalog/product-editor")>
                                        <Icon name="edit" />
                                        "Product editor"
                                        <span class="cat-beta">"Beta"</span>
                                    </a>
                                })}
                                {can_import().then(|| view! {
                                    <button type="button" class="btn btn-line" on:click=move |_| import_for.set(Some(None))>
                                        <Icon name="download" />
                                        "Import products"
                                    </button>
                                })}
                                <NewMenu
                                    project_id=project_for_head.clone()
                                    what="product"
                                    on_scratch=Callback::new(move |_| new_for.set(Some(None)))
                                    on_ai=Callback::new(move |_| with_ai.set(true))
                                />
                            </>
                        })}
                    }.into_any()
                />
                {move || {
                    if let Some(message) = error.get() {
                        return load_error(message, retry);
                    }
                    let (Some(apps_list), Some(products_list)) = (apps.get(), products.get()) else {
                        return loading_rows(4, "Loading products");
                    };
                    if apps_list.is_empty() {
                        return view! {
                            <div class="empty">
                                <h3>"Add an app first"</h3>
                                <p>"Products belong to an app. Add your App Store, Google Play or Test Store app, then add its products here."</p>
                                <a class="btn btn-dark" href=format!("/projects/{project_for_empty}/apps?add=app_store")>
                                    <Icon name="plus" />
                                    "Add an app"
                                </a>
                            </div>
                        }.into_any();
                    }
                    let can_import_now = can_import();
                    if products_list.is_empty() {
                        return view! {
                            <div class="empty">
                                <h3>"No products yet"</h3>
                                <p>
                                    {if can_import_now {
                                        "Import the products you already set up in App Store Connect, Google Play or Stripe, or create one by its store identifier. Then attach them to an entitlement and group them into an offering."
                                    } else {
                                        "Create your first product with its store identifier, then attach it to an entitlement and group products into an offering."
                                    }}
                                </p>
                                <div class="hrow">
                                    {can_import_now.then(|| view! {
                                        <button type="button" class="btn btn-dark" on:click=move |_| import_for.set(Some(None))>
                                            <Icon name="download" />
                                            "Import products"
                                        </button>
                                    })}
                                    <NewMenu project_id=project_for_empty.clone() what="product" variant=if can_import_now { "line" } else { "dark" } on_scratch=Callback::new(move |_| new_for.set(Some(None))) on_ai=Callback::new(move |_| with_ai.set(true)) />
                                </div>
                            </div>
                        }.into_any();
                    }
                    let ents_list = entitlements.get().unwrap_or_default();
                    let ents_loaded = entitlements.get().is_some();
                    let mut ents_by: HashMap<String, Vec<String>> = HashMap::new();
                    for entitlement in &ents_list {
                        for product in entitlement.products.as_ref().map(|products| products.items.clone()).unwrap_or_default() {
                            ents_by.entry(product.id).or_default().push(entitlement.lookup_key.clone());
                        }
                    }
                    let needle = search.get().trim().to_lowercase();
                    let shown = products_list
                        .iter()
                        .filter(|product| {
                            (filter.get() == "all" || product.state == filter.get())
                                && (needle.is_empty()
                                    || product.store_identifier.to_lowercase().contains(&needle)
                                    || product.display_name.clone().unwrap_or_default().to_lowercase().contains(&needle))
                        })
                        .cloned()
                        .collect::<Vec<_>>();
                    let prices_data = prices.get();
                    let groups = apps_list.iter().map(|app| {
                        let mut rows = shown.iter().filter(|product| product.app_id == app.id).cloned().collect::<Vec<_>>();
                        rows.sort_by(|a, b| b.created_at.total_cmp(&a.created_at));
                        let total = products_list.iter().filter(|product| product.app_id == app.id).count();
                        let sync = prices_data.as_ref().and_then(|prices| prices.apps.iter().find(|sync| sync.app_id == app.id)).cloned();
                        (app.clone(), rows, total, sync)
                    }).collect::<Vec<_>>();
                    let project_prices = project_for_prices.clone();
                    view! {
                        <>
                            <div class="cat-toolbar">
                                <div class="seg" role="group" aria-label="Filter products">
                                    {[("all", "All"), ("active", "Active"), ("inactive", "Inactive")].into_iter().map(|(value, label)| {
                                        view! {
                                            <button type="button" aria-pressed=move || (filter.get() == value).to_string() on:click=move |_| filter.set(value)>{label}</button>
                                        }
                                    }).collect_view()}
                                </div>
                                <label class="cat-find">
                                    <Icon name="search" />
                                    <span class="sr">"Search products"</span>
                                    <input placeholder="Search products" prop:value=move || search.get() on:input=move |event| search.set(event_target_value(&event)) />
                                </label>
                            </div>
                            {groups.into_iter().map(|(app, rows, total, sync)| {
                                let app_name = app.name.clone();
                                let app_id = app.id.clone();
                                let app_id_for_new = app_id.clone();
                                let app_id_for_add = app_id.clone();
                                let app_kind = app.kind.clone();
                                let importable = IMPORT_STORES.contains(&app.kind.as_str()) && !NO_CATALOG_API.contains(&app.kind.as_str());
                                let price_store = PRICE_STORES.contains(&app.kind.as_str());
                                let table = if rows.is_empty() {
                                    let note = if total > 0 {
                                        if needle.is_empty() { format!("No {} products for this app.", filter.get()) } else { "No products match your search.".to_string() }
                                    } else {
                                        "No products for this app yet.".to_string()
                                    };
                                    view! {
                                        <div class="pb cat-note">
                                            {note}
                                            {(total == 0).then(|| view! {
                                                <>
                                                    <button type="button" class="cat-lnk" on:click=move |_| new_for.set(Some(Some(app_id_for_add.clone())))>"Add one"</button>
                                                    "."
                                                </>
                                            })}
                                        </div>
                                    }.into_any()
                                } else {
                                    let body = rows.iter().map(|product| {
                                        let detail = format!("{base}/products/{}", product.id);
                                        let row_detail = detail.clone();
                                        let ents = ents_by.get(&product.id).cloned().unwrap_or_default();
                                        let ents_title = if ents.is_empty() {
                                            "Buying this product unlocks nothing yet".to_string()
                                        } else {
                                            ents.join(", ")
                                        };
                                        let duration = if product.kind == "subscription" {
                                            duration_label(product.subscription.as_ref().and_then(|subscription| subscription.duration.as_deref()))
                                        } else {
                                            "—".to_string()
                                        };
                                        let type_text = type_label(&product.kind);
                                        let label = format!("Actions for {}", product.store_identifier);
                                        let menu_items = actions_for(product);
                                        let status = store_status(product.store_details.as_ref().and_then(|details| details.status.as_deref()));
                                        let status_view = match status {
                                            Some((label, tone)) => view! { <Tag tone=tone>{label}</Tag> }.into_any(),
                                            None => {
                                                if app_kind == "test_store" {
                                                    view! { <span class="subtle" title="Test Store products need no store review.">"Test Store"</span> }.into_any()
                                                } else {
                                                    let title = if price_store { "Not read from the store yet. Refresh prices to read it." } else { "This store reports no status." };
                                                    view! { <span class="subtle" title=title>"—"</span> }.into_any()
                                                }
                                            }
                                        };
                                        let ents_view = if !ents_loaded {
                                            "…".to_string().into_any()
                                        } else if ents.is_empty() {
                                            "None".to_string().into_any()
                                        } else {
                                            view! {
                                                <span class="cat-entkey">
                                                    <span class="mono">{ents[0].clone()}</span>
                                                    {(ents.len() > 1).then(|| view! { <span class="subtle">" +" {ents.len() - 1}</span> })}
                                                </span>
                                            }.into_any()
                                        };
                                        let archived = product.state != "active";
                                        view! {
                                            <tr class="row" tabindex="0" on:click=move |_| goto.set(Some(row_detail.clone())) on:keydown={
                                                let detail = detail.clone();
                                                move |event: web_sys::KeyboardEvent| {
                                                    if event.key() == "Enter" {
                                                        goto.set(Some(detail.clone()));
                                                    }
                                                }
                                            }>
                                                <td>
                                                    <PriceCell product=product.clone() to=detail.clone() archived=archived />
                                                    <span class="cat-show-md cat-s">
                                                        {type_text.clone()}
                                                        {(product.kind == "subscription").then(|| format!(" · {duration}"))}
                                                    </span>
                                                </td>
                                                <td class="cat-hide-md">{type_text.clone()}</td>
                                                <td class="num cat-hide-md">{duration.clone()}</td>
                                                <td>{status_view}</td>
                                                <td class=format!("cat-ents cat-hide-sm{}", if ents.is_empty() { " subtle" } else { "" }) title=ents_title>{ents_view}</td>
                                                <td class="num cat-hide-sm">{fmt::date(product.created_at)}</td>
                                                <td class="amt"><Menu label=label items=menu_items /></td>
                                            </tr>
                                        }
                                    }).collect_view();
                                    view! {
                                        <div class="tbl">
                                            <table class="cat-ptable">
                                                <thead>
                                                    <tr>
                                                        <th>"Product"</th>
                                                        <th class="cat-w-type cat-hide-md">"Type"</th>
                                                        <th class="cat-w-dur cat-hide-md">"Duration"</th>
                                                        <th class="cat-w-stat">"Status"</th>
                                                        <th class="cat-w-ent cat-hide-sm">"Entitlements"</th>
                                                        <th class="cat-w-date cat-hide-sm">"Created"</th>
                                                        <th class="cat-w-act amt"><span class="sr">"Actions"</span></th>
                                                    </tr>
                                                </thead>
                                                <tbody>{body}</tbody>
                                            </table>
                                        </div>
                                    }.into_any()
                                };
                                let price_source = if price_store {
                                    sync.map(|sync| price_source(&project_prices, &app_id, &sync)).unwrap_or_else(|| ().into_any())
                                } else {
                                    ().into_any()
                                };
                                view! {
                                    <section class="panel" aria-label=format!("{app_name} products")>
                                        <div class="ph">
                                            <AppName app=app.clone() sub=true />
                                            <span class="hrow">
                                                {importable.then(|| view! {
                                                    <button type="button" class="btn btn-ghost" aria-label=format!("Import products into {app_name}") on:click=move |_| import_for.set(Some(Some(app_id.clone())))>
                                                        <Icon name="download" />
                                                        "Import"
                                                    </button>
                                                })}
                                                <button type="button" class="btn btn-ghost" on:click=move |_| new_for.set(Some(Some(app_id_for_new.clone())))>
                                                    <Icon name="plus" />
                                                    "New"
                                                </button>
                                            </span>
                                        </div>
                                        {price_source}
                                        {table}
                                    </section>
                                }
                            }).collect_view()}
                        </>
                    }.into_any()
                }}
            </div>
            {move || match import_for.get() {
                None => ().into_any(),
                Some(fixed) => match fixed {
                    Some(app_id) => view! {
                        <ImportProductsDialog
                            project_id=project_for_import_dialog.clone()
                            apps=apps.get().unwrap_or_default()
                            app_id=app_id
                            on_close=Callback::new(move |_| import_for.set(None))
                            on_imported=Callback::new(move |_| reload.update(|value| *value += 1))
                        />
                    }.into_any(),
                    None => view! {
                        <ImportProductsDialog
                            project_id=project_for_import_dialog.clone()
                            apps=apps.get().unwrap_or_default()
                            on_close=Callback::new(move |_| import_for.set(None))
                            on_imported=Callback::new(move |_| reload.update(|value| *value += 1))
                        />
                    }.into_any(),
                },
            }}
            {move || match new_for.get() {
                None => ().into_any(),
                Some(fixed) => match fixed {
                    Some(app_id) => view! {
                        <NewProductDialog
                            project_id=project_for_new_dialog.clone()
                            apps=apps.get().unwrap_or_default()
                            app_id=app_id
                            on_close=Callback::new(move |_| new_for.set(None))
                            on_created=Callback::new(move |_| {
                                if filter.get_untracked() == "inactive" {
                                    filter.set("active");
                                }
                                reload.update(|value| *value += 1);
                            })
                        />
                    }.into_any(),
                    None => view! {
                        <NewProductDialog
                            project_id=project_for_new_dialog.clone()
                            apps=apps.get().unwrap_or_default()
                            on_close=Callback::new(move |_| new_for.set(None))
                            on_created=Callback::new(move |_| {
                                if filter.get_untracked() == "inactive" {
                                    filter.set("active");
                                }
                                reload.update(|value| *value += 1);
                            })
                        />
                    }.into_any(),
                },
            }}
            {move || with_ai.get().then(|| view! {
                <CreateWithAiDialog
                    project_id=project_for_ai_dialog.clone()
                    what="product"
                    apps=apps.get().unwrap_or_default()
                    on_close=Callback::new(move |_| with_ai.set(false))
                />
            })}
        </Shell>
    }
}

/// Where an app's prices come from, when they were read, and Refresh (`PriceSource`).
fn price_source(project_id: &str, app_id: &str, sync: &PriceSync) -> AnyView {
    let store = "App Store Connect";
    let body = if !sync.can_read_prices {
        let reason = sync.reason.clone().unwrap_or_default();
        view! {
            <Icon name="warn" />
            <span>
                {reason} " "
                <a class="cat-lnk" href=format!("/projects/{project_id}/apps/{app_id}")>"App settings"</a>
            </span>
        }
        .into_any()
    } else if sync.status == "never" {
        view! { <span>"Prices and status have not been read from " {store} " yet."</span> }
            .into_any()
    } else if sync.status == "failing" {
        view! { <span class="cat-err">"The last read from " {store} " failed."</span> }.into_any()
    } else {
        view! { <span>"Prices and status from " {store} "."</span> }.into_any()
    };
    view! {
        <div class="cat-pricesrc" data-testid=format!("price-source-{app_id}")>{body}</div>
    }
    .into_any()
}
