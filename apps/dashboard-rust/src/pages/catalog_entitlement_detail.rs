//! Entitlement detail (/projects/:id/product-catalog/entitlements/:entitlementId), ported from
//! `Entitlements.tsx`'s `EntitlementDetail`: head facts, associated products, attach/detach,
//! archive/delete and the REST API identifier. "New" creates a product and attaches it.

use leptos::prelude::*;
use leptos_router::hooks::{use_navigate, use_params_map};
use leptos_router::NavigateOptions;
use wasm_bindgen_futures::spawn_local;

use crate::api;
use crate::components::icons::Icon;
use crate::components::ui::{Copy, Dialog, Menu, MenuItem, Panel, Tag};
use crate::fmt;
use crate::pages::catalog::{
    count, list_all, load_error, loading_rows, v2, App, Entitlement, NewProductDialog, Product,
};
use crate::pages::catalog::{AppName, ProductCell};
use crate::pages::settings_ui::ConfirmDialog;
use crate::pages::setup_ui::KeyValue;
use crate::pages::shell::Shell;

#[component]
pub fn EntitlementDetailPage() -> impl IntoView {
    let params = use_params_map();
    let project = move || params.read().get("id").unwrap_or_default();
    let entitlement = move || params.read().get("entitlement_id").unwrap_or_default();
    view! {
        <EntitlementDetail
            project_id=Signal::derive(project)
            entitlement_id=Signal::derive(entitlement)
        />
    }
}

#[component]
fn EntitlementDetail(project_id: Signal<String>, entitlement_id: Signal<String>) -> impl IntoView {
    let entitlements = RwSignal::new(None::<Vec<Entitlement>>);
    let apps = RwSignal::new(Vec::<App>::new());
    let products = RwSignal::new(Vec::<Product>::new());
    let error = RwSignal::new(None::<String>);
    let reload = RwSignal::new(0_u32);
    let editing = RwSignal::new(false);
    let deleting = RwSignal::new(false);
    let attaching = RwSignal::new(false);
    let creating = RwSignal::new(false);
    let detaching = RwSignal::new(None::<Product>);
    let navigate = use_navigate();

    let project_for_load = project_id;
    Effect::new(move |_| {
        let _ = reload.get();
        let project = project_for_load.get();
        if project.is_empty() {
            return;
        }
        let project_ents = project.clone();
        spawn_local(async move {
            match list_all::<Entitlement>(&format!(
                "{}/entitlements?expand=items.product",
                v2(&project_ents)
            ))
            .await
            {
                Ok(list) => entitlements.set(Some(list)),
                Err(failure) => error.set(Some(failure.message)),
            }
        });
        let project_apps = project.clone();
        spawn_local(async move {
            if let Ok(list) = list_all::<App>(&format!("{}/apps", v2(&project_apps))).await {
                apps.set(list);
            }
        });
        spawn_local(async move {
            if let Ok(list) = list_all::<Product>(&format!(
                "{}/products?expand=items.indicative_price&expand=items.store_details",
                v2(&project)
            ))
            .await
            {
                products.set(list);
            }
        });
    });

    let project_for_shell = project_id.get_untracked();
    let project_for_crumbs = project_for_shell.clone();
    let crumb_view = {
        let project = project_for_crumbs;
        let current = move || {
            entitlements
                .get()
                .and_then(|list| {
                    let id = entitlement_id.get();
                    list.into_iter().find(|entitlement| entitlement.id == id)
                })
                .map(|entitlement| entitlement.lookup_key)
                .unwrap_or_else(|| "…".to_string())
        };
        view! {
            <>
                <a class="cat-crumb-up" href=format!("/projects/{project}/product-catalog/entitlements")>"Product catalog"</a>
                <span class="cat-crumb-up">"/"</span>
                " "
                <a class="cat-crumb" href=format!("/projects/{project}/product-catalog/entitlements")>"Entitlements"</a>
                <span>"/"</span>
                <b class="cat-crumb-cur" title=current>{current}</b>
            </>
        }
        .into_any()
    };
    let project_for_actions = project_for_shell.clone();
    let project_for_delete = project_for_shell.clone();
    let navigate_for_delete = navigate.clone();
    let delete = Callback::new(move |()| {
        let project = project_for_delete.clone();
        let id = entitlement_id.get_untracked();
        let navigate = navigate_for_delete.clone();
        spawn_local(async move {
            let _ = api::delete::<serde_json::Value>(&format!(
                "{}/entitlements/{}",
                v2(&project),
                crate::fmt::encode_uri_component(&id)
            ))
            .await;
            navigate(
                &format!("/projects/{project}/product-catalog/entitlements"),
                NavigateOptions::default(),
            );
        });
        deleting.set(false);
    });
    let project_for_state = project_for_actions.clone();
    let set_state = Callback::new(move |action: String| {
        let project = project_for_state.clone();
        let id = entitlement_id.get_untracked();
        spawn_local(async move {
            let _ = api::post::<serde_json::Value, _>(
                &format!("{}/entitlements/{}/actions/{}", v2(&project), id, action),
                &serde_json::json!({}),
            )
            .await;
            reload.update(|value| *value += 1);
        });
    });
    let project_for_attach = project_for_shell.clone();
    let attach = Callback::new(move |ids: Vec<String>| {
        let project = project_for_attach.clone();
        let entitlement_id = entitlement_id.get_untracked();
        spawn_local(async move {
            let body = serde_json::json!({ "product_ids": ids });
            let _ = api::post::<serde_json::Value, _>(
                &format!(
                    "{}/entitlements/{}/actions/attach_products",
                    v2(&project),
                    entitlement_id
                ),
                &body,
            )
            .await;
            reload.update(|value| *value += 1);
        });
        attaching.set(false);
    });
    let project_for_detach = project_for_shell.clone();
    let detach = Callback::new(move |product_id: String| {
        let project = project_for_detach.clone();
        let entitlement_id = entitlement_id.get_untracked();
        spawn_local(async move {
            let body = serde_json::json!({ "product_ids": [product_id] });
            let _ = api::post::<serde_json::Value, _>(
                &format!(
                    "{}/entitlements/{}/actions/detach_products",
                    v2(&project),
                    entitlement_id
                ),
                &body,
            )
            .await;
            reload.update(|value| *value += 1);
        });
        detaching.set(None);
    });

    view! {
        <Shell title="Entitlement" project_id=project_for_shell crumbs=crumb_view>
            <div class="page cat-detail">
                {move || error.get().map(|message| load_error(message, Callback::new(move |_| reload.update(|value| *value += 1))))}
                {move || (entitlements.get().is_none() && error.get().is_none()).then(|| loading_rows(5, "Loading entitlement"))}
                {move || entitlements.get().and_then(|list| {
                    let id = entitlement_id.get();
                    list.into_iter().find(|entitlement| entitlement.id == id)
                }).map(|entitlement| {
                    let project_for_actions = project_for_actions.clone();
                    let apps_now = apps.get();
                    let apps_for_new = apps_now.clone();
                    let products_now = products.get();
                    let attached = entitlement.products.as_ref().map(|page| page.items.clone()).unwrap_or_default();
                    let attached_count = attached.len();
                    let attached_for_dialog = attached.clone();
                    let key_for_delete = entitlement.lookup_key.clone();
                    let inactive = entitlement.state == "inactive";
                    let state_action = if inactive { "unarchive" } else { "archive" };
                    let key = entitlement.lookup_key.clone();
                    let project = project_for_actions.clone();
                    let lookup = key.clone();
                    let entitlement_for_edit = entitlement.clone();
                    let entitlement_id_for_new = StoredValue::new(entitlement.id.clone());
                    let project_for_new = project_for_actions.clone();
                    let project_for_new_attach = StoredValue::new(project_for_actions.clone());
                    let menu_items = vec![
                        MenuItem::action(if inactive { "Unarchive" } else { "Archive" }, if inactive { "refresh" } else { "archive" }, Callback::new({
                                                        let action = state_action.to_string();
                            move |_| set_state.run(action.clone())
                        })),
                    ];
                    let rows = attached.iter().map(|product| {
                        let product = product.clone();
                        let app = apps_now.iter().find(|app| app.id == product.app_id).cloned();
                        let product_for_detach = product.clone();
                        view! {
                            <tr>
                                <td><ProductCell product=product.clone() to=format!("/projects/{project}/product-catalog/products/{}", product.id) /></td>
                                <td>{match app { Some(app) => view! { <AppName app=app /> }.into_any(), None => view! { <span class="subtle">"Deleted app"</span> }.into_any() }}</td>
                                <td class="num">{fmt::date(product.created_at)}</td>
                                <td class="amt"><button type="button" class="btn btn-ghost" aria-label=format!("Detach {}", product.store_identifier) on:click=move |_| detaching.set(Some(product_for_detach.clone()))><Icon name="close" />"Detach"</button></td>
                            </tr>
                        }
                    }).collect_view();
                    view! {
                        <>
                            <div class="head">
                                <div class="cat-titlerow">
                                    <h1>{key.clone()}</h1>
                                    {inactive.then(|| view! { <Tag>"Archived"</Tag> })}
                                </div>
                                <div class="actions">
                                    <Menu label="More actions".to_string() items=menu_items />
                                    <button type="button" class="btn btn-danger" on:click=move |_| deleting.set(true)><Icon name="trash" />"Delete"</button>
                                    <button type="button" class="btn btn-dark" on:click=move |_| editing.set(true)><Icon name="edit" />"Edit"</button>
                                </div>
                            </div>
                            {inactive.then(|| view! {
                                <div class="banner warn"><span><b>"Archived."</b>" No customer has "<code>{key.clone()}</code>" while it is archived. Unarchive it from the actions menu to restore access."</span></div>
                            })}
                            <KeyValue rows=vec![
                                ("Identifier".to_string(), view! { <Copy value=key.clone() /> }.into_any()),
                                ("Display name".to_string(), view! { {entitlement.display_name.clone()} }.into_any()),
                                ("Status".to_string(), view! {
                                    {if inactive { view! { <Tag>"Archived"</Tag> }.into_any() } else { view! { <Tag tone="up">"Active"</Tag> }.into_any() }}
                                }.into_any()),
                                ("Created".to_string(), view! { <span class="mono">{fmt::date_time(entitlement.created_at)}</span> }.into_any()),
                            ] />
                            <Panel flush=true title="Associated products".to_string() link=view! {
                                <span class="actions">
                                    <button type="button" class="btn btn-ghost" disabled=apps_now.is_empty() title=if apps_now.is_empty() { "Add an app first" } else { "" } on:click=move |_| creating.set(true)><Icon name="plus" />"New"</button>
                                    <button type="button" class="btn btn-ghost" on:click=move |_| attaching.set(true)><Icon name="link" />"Attach"</button>
                                </span>
                            }.into_any()>
                                {if attached.is_empty() {
                                    view! { <div class="pb cat-note"><b>"No products unlock this entitlement yet."</b>" Attach the products that grant "{key.clone()}", on every store you sell on."</div> }.into_any()
                                } else {
                                    view! {
                                        <div class="tbl"><table>
                                            <thead><tr><th>"Product"</th><th>"App"</th><th>"Created"</th><th class="amt">"Detach"</th></tr></thead>
                                            <tbody>{rows}</tbody>
                                        </table></div>
                                    }.into_any()
                                }}
                            </Panel>
                            <div class="cat-apiid"><b>"REST API identifier"</b><Copy value=entitlement.id.clone() /></div>
                            {move || editing.get().then(|| view! {
                                <EditEntitlementDialog
                                    project_id=project_for_actions.clone()
                                    entitlement=entitlement_for_edit.clone()
                                    on_close=Callback::new(move |_| editing.set(false))
                                    on_saved=Callback::new(move |_| { editing.set(false); reload.update(|value| *value += 1); })
                                />
                            })}
                            {move || creating.get().then(|| view! {
                                <NewProductDialog
                                    project_id=project_for_new.clone()
                                    apps=apps_for_new.clone()
                                    on_close=Callback::new(move |_| creating.set(false))
                                    on_created=Callback::new(move |product: Product| {
                                        let project = project_for_new_attach.get_value();
                                        let entitlement = entitlement_id_for_new.get_value();
                                        spawn_local(async move {
                                            let _ = api::post::<serde_json::Value, _>(
                                                &format!(
                                                    "{}/entitlements/{}/actions/attach_products",
                                                    v2(&project),
                                                    entitlement
                                                ),
                                                &serde_json::json!({ "product_ids": [product.id] }),
                                            )
                                            .await;
                                            reload.update(|value| *value += 1);
                                        });
                                    })
                                />
                            })}
                            {move || {
                                let key_for_delete = key_for_delete.clone();
                                deleting.get().then(|| view! {
                                <ConfirmDialog
                                    title="Delete this entitlement?".to_string()
                                    confirm_label="Delete entitlement".to_string()
                                    danger=true
                                    on_confirm=delete
                                    on_close=Callback::new(move |_| deleting.set(false))
                                >
                                    <p>"This deletes "<code>{key_for_delete.clone()}</code>" and detaches its "{count(attached_count, "product", "products")}". It cannot be undone. The products stay."</p>
                                </ConfirmDialog>
                            })}}
                            {move || attaching.get().then(|| view! {
                                <AttachProductsDialog
                                    product_list=products_now.clone()
                                    apps=apps_now.clone()
                                    attached=attached_for_dialog.clone()
                                    on_attach=attach
                                    on_close=Callback::new(move |_| attaching.set(false))
                                />
                            })}
                            {move || detaching.get().map(|detached| view! {
                                <ConfirmDialog
                                    title="Detach this product?".to_string()
                                    confirm_label="Detach".to_string()
                                    danger=true
                                    on_confirm={
                                        let product_id = detached.id.clone();
                                        Callback::new(move |_| detach.run(product_id.clone()))
                                    }
                                    on_close=Callback::new(move |_| detaching.set(None))
                                >
                                    <p>"The product stops unlocking this entitlement. The change is retroactive: customers who bought only this product lose it."</p>
                                </ConfirmDialog>
                            })}
                            {let _ = lookup; ().into_any()}
                        </>
                    }.into_any()
                })}
            </div>
        </Shell>
    }
}

#[component]
fn EditEntitlementDialog(
    project_id: String,
    entitlement: Entitlement,
    on_close: Callback<()>,
    on_saved: Callback<()>,
) -> impl IntoView {
    let name = RwSignal::new(entitlement.display_name.clone());
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let id = entitlement.id.clone();
    let project = project_id;
    let close = on_close;
    let save = Callback::new(move |()| {
        if busy.get_untracked() {
            return;
        }
        busy.set(true);
        error.set(None);
        let project = project.clone();
        let id = id.clone();
        let name = name.get_untracked().trim().to_string();
        spawn_local(async move {
            let body = serde_json::json!({ "display_name": name });
            match api::post::<Entitlement, _>(
                &format!("{}/entitlements/{}", v2(&project), id),
                &body,
            )
            .await
            {
                Ok(_) => on_saved.run(()),
                Err(failure) => {
                    error.set(Some(failure.message));
                    busy.set(false);
                }
            }
        });
    });
    let save_button = save;
    let footer = view! {
        <button type="button" class="btn btn-line" on:click=move |_| close.run(())>"Cancel"</button>
        <button type="button" class="btn btn-dark" disabled=move || busy.get() on:click=move |_| save_button.run(())>{move || if busy.get() { "Saving…" } else { "Save" }}</button>
    }.into_any();
    view! {
        <Dialog title="Edit entitlement".to_string() footer=footer on_close=on_close>
            <form style="display: flex; flex-direction: column; gap: 14px" on:submit=move |event: web_sys::SubmitEvent| { event.prevent_default(); save.run(()); } novalidate id="edit-ent">
                <div class="field">
                    <label for="ee-key">"Identifier"</label>
                    <input id="ee-key" class="input mono" value=entitlement.lookup_key.clone() disabled />
                    <span class="hint">"Identifiers cannot be changed. Create a new entitlement to use another key."</span>
                </div>
                <div class="field">
                    <label for="ee-name">"Display name"</label>
                    <input id="ee-name" class="input" autofocus prop:value=move || name.get() on:input=move |event| name.set(event_target_value(&event)) />
                    {error.get().map(|message| view! { <span class="err" role="alert">{message}</span> })}
                </div>
            </form>
        </Dialog>
    }
}

#[component]
fn AttachProductsDialog(
    product_list: Vec<Product>,
    apps: Vec<App>,
    attached: Vec<Product>,
    on_attach: Callback<Vec<String>>,
    on_close: Callback<()>,
) -> impl IntoView {
    let have = attached
        .into_iter()
        .map(|product| product.id)
        .collect::<std::collections::HashSet<_>>();
    let available = product_list
        .into_iter()
        .filter(|product| !have.contains(&product.id))
        .collect::<Vec<_>>();
    let selected = RwSignal::new(std::collections::HashSet::<String>::new());
    let query = RwSignal::new(String::new());
    let close = on_close;
    let total = available.len();
    let footer = view! {
        <button type="button" class="btn btn-line" on:click=move |_| close.run(())>"Cancel"</button>
        <button type="button" class="btn btn-dark" disabled=move || selected.get().is_empty() on:click=move |_| on_attach.run(selected.get_untracked().into_iter().collect())>{move || if selected.get().is_empty() { "Attach".to_string() } else { format!("Attach {}", count(selected.get().len(), "product", "products")) }}</button>
    }.into_any();
    view! {
        <Dialog title="Attach products".to_string() footer=footer on_close=on_close>
            <p class="cat-lead">"Customers who buy any selected product get the entitlement, including past purchasers."</p>
            {if total == 0 {
                view! { <p class="cat-note">"Every product is already attached. Create a new product with “New”."</p> }.into_any()
            } else {
                view! {
                    <>
                        <label class="cat-toolbar" style="gap: 0">
                            <span class="cat-find" style="max-width: none"><Icon name="search" /><span class="sr">"Search products"</span><input placeholder="Search products" prop:value=move || query.get() on:input=move |event| query.set(event_target_value(&event)) /></span>
                        </label>
                        <div class="cat-checks" role="group" aria-label="Products">
                            {apps.iter().map(|app| {
                                let list = available.iter().filter(|product| product.app_id == app.id && {
                                    let needle = query.get().trim().to_lowercase();
                                    needle.is_empty() || product.store_identifier.to_lowercase().contains(&needle) || product.display_name.clone().unwrap_or_default().to_lowercase().contains(&needle)
                                }).cloned().collect::<Vec<_>>();
                                if list.is_empty() { return ().into_any(); }
                                view! {
                                    <div>
                                        <div class="cat-grp"><AppName app=app.clone() /></div>
                                        {list.iter().map(|product| {
                                            let product = product.clone();
                                            let checked = selected.get().contains(&product.id);
                                            let id = product.id.clone();
                                            view! {
                                                <label><input type="checkbox" prop:checked=checked on:change=move |event| {
                                                    let value = event_target_checked(&event);
                                                    selected.update(|selected| { if value { selected.insert(id.clone()); } else { selected.remove(&id); } });
                                                } /><ProductCell product=product.clone() />{if product.state == "inactive" { view! { <Tag>"Archived"</Tag> }.into_any() } else { ().into_any() }}</label>
                                            }
                                        }).collect_view()}
                                    </div>
                                }.into_any()
                            }).collect_view()}
                        </div>
                    </>
                }.into_any()
            }}
        </Dialog>
    }
}
