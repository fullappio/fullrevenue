//! Product detail (/projects/:id/product-catalog/products/:productId), ported from
//! `Products.tsx`'s `ProductDetail`: head facts, Test Store prices, store prices and status,
//! entitlements, offerings and the REST API identifier. Archive/delete and the edit dialog are
//! wired; the store price panel is read-only here (the Product editor owns CSV changes).

use leptos::prelude::*;
use leptos_router::hooks::{use_navigate, use_params_map};
use leptos_router::NavigateOptions;
use wasm_bindgen_futures::spawn_local;

use crate::api;
use crate::components::icons::Icon;
use crate::components::ui::{Copy, Dialog, Menu, MenuItem, Panel, Tag};
use crate::fmt;
use crate::pages::catalog::AppName;
use crate::pages::catalog::{
    duration_label, list_all, load_error, loading_rows, price_and_period, price_label,
    product_name, store_status, type_label, v2, App, Entitlement, Offering, Product, ProductPrice,
};
use crate::pages::catalog_store_prices::StorePricesPanel;
use crate::pages::settings_ui::ConfirmDialog;
use crate::pages::setup_ui::KeyValue;
use crate::pages::shell::Shell;

const PRICE_STORES: [&str; 3] = ["app_store", "mac_app_store", "play_store"];

fn is_price_store(kind: &str) -> bool {
    PRICE_STORES.contains(&kind)
}

#[component]
pub fn ProductDetailPage() -> impl IntoView {
    let params = use_params_map();
    let project = move || params.read().get("id").unwrap_or_default();
    let product = move || params.read().get("product_id").unwrap_or_default();
    view! {
        <ProductDetail project_id=Signal::derive(project) product_id=Signal::derive(product) />
    }
}

#[component]
fn ProductDetail(project_id: Signal<String>, product_id: Signal<String>) -> impl IntoView {
    let products = RwSignal::new(None::<Vec<Product>>);
    let apps = RwSignal::new(Vec::<App>::new());
    let entitlements = RwSignal::new(Vec::<Entitlement>::new());
    let offerings = RwSignal::new(Vec::<Offering>::new());
    let prices = RwSignal::new(Vec::<ProductPrice>::new());
    let store_prices = RwSignal::new(None::<crate::pages::catalog::StorePrices>);
    let error = RwSignal::new(None::<String>);
    let reload = RwSignal::new(0_u32);
    let editing = RwSignal::new(false);
    let deleting = RwSignal::new(false);
    let attaching = RwSignal::new(false);
    let detaching = RwSignal::new(None::<Entitlement>);
    let navigate = use_navigate();

    let project_for_load = project_id;
    let product_for_load = product_id;
    Effect::new(move |_| {
        let _ = reload.get();
        let project = project_for_load.get();
        if project.is_empty() {
            return;
        }
        let project_products = project.clone();
        spawn_local(async move {
            match list_all::<Product>(&format!(
                "{}/products?expand=items.indicative_price&expand=items.store_details",
                v2(&project_products)
            ))
            .await
            {
                Ok(list) => products.set(Some(list)),
                Err(failure) => error.set(Some(failure.message)),
            }
        });
        let project_apps = project.clone();
        spawn_local(async move {
            if let Ok(list) = list_all::<App>(&format!("{}/apps", v2(&project_apps))).await {
                apps.set(list);
            }
        });
        let project_ents = project.clone();
        spawn_local(async move {
            if let Ok(list) = list_all::<Entitlement>(&format!(
                "{}/entitlements?expand=items.product",
                v2(&project_ents)
            ))
            .await
            {
                entitlements.set(list);
            }
        });
        let project_offs = project.clone();
        spawn_local(async move {
            if let Ok(list) = list_all::<Offering>(&format!(
                "{}/offerings?expand=items.package.product",
                v2(&project_offs)
            ))
            .await
            {
                offerings.set(list);
            }
        });
        let project_store = project.clone();
        spawn_local(async move {
            if let Ok(answer) = api::get::<crate::pages::catalog::StorePrices>(&format!(
                "{}/store_prices",
                v2(&project_store)
            ))
            .await
            {
                store_prices.set(Some(answer));
            }
        });
        let id = product_for_load.get();
        if !id.is_empty() {
            spawn_local(async move {
                if let Ok(list) = api::get::<Vec<ProductPrice>>(&format!(
                    "{}/products/{}/prices",
                    v2(&project),
                    crate::fmt::encode_uri_component(&id)
                ))
                .await
                {
                    prices.set(list);
                }
            });
        }
    });

    let project_for_shell = project_id.get_untracked();
    let project_for_crumbs = project_for_shell.clone();
    let crumb_view = {
        let project = project_for_crumbs;
        let current = move || {
            products
                .get()
                .and_then(|list| {
                    let id = product_id.get();
                    list.into_iter().find(|product| product.id == id)
                })
                .map(|product| product.store_identifier)
                .unwrap_or_else(|| "…".to_string())
        };
        view! {
            <>
                <a class="cat-crumb-up" href=format!("/projects/{project}/product-catalog/products")>"Product catalog"</a>
                <span class="cat-crumb-up">"/"</span>
                " "
                <a class="cat-crumb" href=format!("/projects/{project}/product-catalog/products")>"Products"</a>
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
        let id = product_id.get_untracked();
        let navigate = navigate_for_delete.clone();
        spawn_local(async move {
            let _ = api::delete::<serde_json::Value>(&format!(
                "{}/products/{}",
                v2(&project),
                crate::fmt::encode_uri_component(&id)
            ))
            .await;
            navigate(
                &format!("/projects/{project}/product-catalog/products"),
                NavigateOptions::default(),
            );
        });
        deleting.set(false);
    });
    let project_for_state = project_for_actions.clone();
    let set_state = Callback::new(move |action: String| {
        let project = project_for_state.clone();
        let id = product_id.get_untracked();
        spawn_local(async move {
            let _ = api::post::<serde_json::Value, _>(
                &format!("{}/products/{}/actions/{}", v2(&project), id, action),
                &serde_json::json!({}),
            )
            .await;
            reload.update(|value| *value += 1);
        });
    });
    let project_for_attach = project_for_shell.clone();
    let attach_product = Callback::new(
        move |(entitlement_id, product_id_value): (String, String)| {
            let project = project_for_attach.clone();
            spawn_local(async move {
                let body = serde_json::json!({ "product_ids": [product_id_value] });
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
        },
    );
    let project_for_detach = project_for_shell.clone();
    let detach_product = Callback::new(
        move |(entitlement_id, product_id_value): (String, String)| {
            let project = project_for_detach.clone();
            spawn_local(async move {
                let body = serde_json::json!({ "product_ids": [product_id_value] });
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
        },
    );

    view! {
        <Shell title="Product" project_id=project_for_shell crumbs=crumb_view>
            <div class="page cat-detail">
                {move || error.get().map(|message| load_error(message, Callback::new(move |_| reload.update(|value| *value += 1))))}
                {move || (products.get().is_none() && error.get().is_none()).then(|| loading_rows(5, "Loading product"))}
                {move || products.get().and_then(|list| {
                    let id = product_id.get();
                    list.into_iter().find(|product| product.id == id)
                }).map(|product| {
                    let product_for_attach = product.clone();
                    let product_id_for_detach = product.id.clone();
                    let app = apps.get().into_iter().find(|app| app.id == product.app_id);
                    let ents = entitlements.get().into_iter().filter(|entitlement| {
                        entitlement.products.as_ref().map(|page| page.items.iter().any(|item| item.id == product.id)).unwrap_or(false)
                    }).collect::<Vec<_>>();
                    let mut pkgs = Vec::<(Offering, String)>::new();
                    for offering in offerings.get() {
                        for package in offering.packages.clone().unwrap_or_default().items {
                            for item in package.products.clone().unwrap_or_default().items {
                                if item.product.id == product.id {
                                    pkgs.push((offering.clone(), package.lookup_key.clone()));
                                }
                            }
                        }
                    }
                    let name = product_name(&product);
                    let store_identifier = product.store_identifier.clone();
                    let inactive = product.state == "inactive";
                    let project = project_for_actions.clone();
                    let project_for_links = project.clone();
                    let product_for_edit = product.clone();
                    let project_for_detail = project.clone();
                    let is_test_store = app.as_ref().map(|app| app.kind == "test_store").unwrap_or(false);
                    let app_is_price_store = app.as_ref().map(|app| is_price_store(&app.kind)).unwrap_or(false);
                    let product_prices = prices.get();
                    let test_price = {
                        let mut list = product_prices.clone();
                        if list.is_empty() {
                            if let Some(price) = product.indicative_price.clone() {
                                list.push(ProductPrice { currency: price.currency, amount_micros: price.amount_micros });
                            }
                        }
                        list
                    };
                    let price_text = price_and_period(&product);
                    let store_status_text = store_status(product.store_details.as_ref().and_then(|details| details.status.as_deref()));
                    let state_action = if inactive { "unarchive" } else { "archive" };
                    let menu_items = vec![
                        MenuItem::action(if inactive { "Unarchive" } else { "Archive" }, if inactive { "refresh" } else { "archive" }, Callback::new({
                                                        let action = state_action.to_string();
                            move |_| set_state.run(action.clone())
                        })),
                    ];
                    let entitlement_rows = ents.iter().map(|entitlement| {
                        let entitlement = entitlement.clone();
                        let detach = entitlement.clone();
                        view! {
                            <tr>
                                <td class="mono"><a class="cat-lnk" href=format!("/projects/{project_for_links}/product-catalog/entitlements/{}", entitlement.id)>{entitlement.lookup_key.clone()}</a></td>
                                <td>{entitlement.display_name.clone()}</td>
                                <td class="amt"><button type="button" class="btn btn-ghost" on:click=move |_| detaching.set(Some(detach.clone()))><Icon name="close" />"Detach"</button></td>
                            </tr>
                        }
                    }).collect_view();
                    let offering_rows = pkgs.iter().map(|(offering, package)| view! {
                        <tr>
                            <td><span class="cat-idc"><a class="cat-lnk" href=format!("/projects/{project_for_links}/product-catalog/offerings/{}", offering.id)>{offering.lookup_key.clone()}</a>{offering.is_current.then(|| view! { <Tag tone="gold">"Default"</Tag> })}</span></td>
                            <td class="mono">{package.clone()}</td>
                        </tr>
                    }).collect_view();
                    view! {
                        <>
                            <div class="head">
                                <div class="cat-titlerow">
                                    <h1>{name.clone()}</h1>
                                    {inactive.then(|| view! { <Tag>"Archived"</Tag> })}
                                </div>
                                <div class="actions">
                                    <Menu label="More actions".to_string() items=menu_items />
                                    <button type="button" class="btn btn-danger" on:click=move |_| deleting.set(true)><Icon name="trash" />"Delete"</button>
                                    <button type="button" class="btn btn-dark" on:click=move |_| editing.set(true)><Icon name="edit" />"Edit"</button>
                                </div>
                            </div>
                            <KeyValue rows={
                                let mut rows = vec![
                                    ("Store identifier".to_string(), view! { <Copy value=product.store_identifier.clone() /> }.into_any()),
                                    ("App".to_string(), view! { {match app.clone() { Some(app) => view! { <AppName app=app sub=true /> }.into_any(), None => view! { <span class="subtle">"Deleted app"</span> }.into_any() }} }.into_any()),
                                    ("Type".to_string(), view! { {type_label(&product.kind)} }.into_any()),
                                ];
                                if product.kind == "subscription" {
                                    let duration = product.subscription.as_ref().and_then(|subscription| subscription.duration.clone());
                                    rows.push(("Duration".to_string(), view! {
                                        {match duration.clone() {
                                            Some(duration) => view! { <span>{duration_label(Some(&duration))}" "<span class="mono subtle">{duration}</span></span> }.into_any(),
                                            None => view! { <span class="subtle">"Not set. Edit the product to set it; MRR uses it."</span> }.into_any(),
                                        }}
                                    }.into_any()));
                                }
                                if is_test_store {
                                    rows.push(("Test Store prices".to_string(), view! {
                                        <span class="mono" data-testid="test-store-prices">
                                            {if test_price.is_empty() {
                                                view! { <span class="subtle">"None. The SDK shows USD 0.00; edit the product to set a price."</span> }.into_any()
                                            } else {
                                                test_price.iter().enumerate().map(|(index, price)| {
                                                    let text = price_label(price.amount_micros, &price.currency);
                                                    view! {
                                                        <span>{if index > 0 { " · " } else { "" }}{text}{if index == 0 && test_price.len() > 1 { view! { <span class="subtle">" default"</span> }.into_any() } else { ().into_any() }}</span>
                                                    }
                                                }).collect_view().into_any()
                                            }}
                                        </span>
                                    }.into_any()));
                                }
                                if app_is_price_store {
                                    rows.push(("Store price".to_string(), view! {
                                        {match price_text.clone() {
                                            Some(price) => view! { <span class="mono">{price}{product.store_details.as_ref().and_then(|details| details.price.as_ref()).and_then(|price| price.territory.clone()).map(|territory| view! { <span class="subtle">" · "{territory}</span> })}</span> }.into_any(),
                                            None => view! { <span class="subtle">{if product.store_details.is_some() { "No price in the store yet." } else { "Not read from the store yet." }}</span> }.into_any(),
                                        }}
                                    }.into_any()));
                                    rows.push(("Store status".to_string(), view! {
                                        {match store_status_text {
                                            Some((label, tone)) => view! { <Tag tone=tone>{label}</Tag> }.into_any(),
                                            None => view! { <span class="subtle">"—"</span> }.into_any(),
                                        }}
                                    }.into_any()));
                                }
                                rows.push(("Display name".to_string(), view! {
                                    {match product.display_name.clone().filter(|name| !name.is_empty()) { Some(name) => view! { {name} }.into_any(), None => view! { <span class="subtle">"None"</span> }.into_any() }}
                                }.into_any()));
                                rows.push(("Status".to_string(), view! {
                                    {if inactive { view! { <Tag>"Archived"</Tag> }.into_any() } else { view! { <Tag tone="up">"Active"</Tag> }.into_any() }}
                                }.into_any()));
                                rows.push(("Created".to_string(), view! { <span class="mono">{fmt::date_time(product.created_at)}</span> }.into_any()));
                                rows
                            } />
                            {if app_is_price_store {
                                app.clone().map(|app| view! {
                                    <StorePricesPanel
                                        project_id=project.clone()
                                        app=app
                                        product=product.clone()
                                        prices=store_prices.get()
                                        on_refresh=Callback::new(move |_| reload.update(|value| *value += 1))
                                    />
                                }).into_any()
                            } else {
                                ().into_any()
                            }}
                            <Panel flush=true title="Entitlements".to_string() link=view! {
                                <button type="button" class="btn btn-ghost" on:click=move |_| attaching.set(true)><Icon name="link" />"Attach"</button>
                            }.into_any()>
                                {if ents.is_empty() {
                                    view! { <div class="pb cat-note">"This product unlocks no entitlement yet, so buying it grants no access. Attach it to one, such as "<code>"pro"</code>"."</div> }.into_any()
                                } else {
                                    view! {
                                        <div class="tbl"><table>
                                            <thead><tr><th>"Identifier"</th><th>"Display name"</th><th class="amt">"Detach"</th></tr></thead>
                                            <tbody>{entitlement_rows}</tbody>
                                        </table></div>
                                    }.into_any()
                                }}
                            </Panel>
                            <Panel flush=true title="Offerings".to_string()>
                                {if pkgs.is_empty() {
                                    view! { <div class="pb cat-note">"Not in any offering. Add it to a package so your paywall can sell it."</div> }.into_any()
                                } else {
                                    view! {
                                        <div class="tbl"><table>
                                            <thead><tr><th>"Offering"</th><th>"Package"</th></tr></thead>
                                            <tbody>{offering_rows}</tbody>
                                        </table></div>
                                    }.into_any()
                                }}
                            </Panel>
                            <div class="cat-apiid"><b>"REST API identifier"</b><Copy value=product.id.clone() /></div>
                            {move || editing.get().then(|| view! {
                                <EditProductDialog
                                    project_id=project_for_detail.clone()
                                    product=product_for_edit.clone()
                                    app=app.clone()
                                    on_close=Callback::new(move |_| editing.set(false))
                                    on_saved=Callback::new(move |_| { editing.set(false); reload.update(|value| *value += 1); })
                                />
                            })}
                            {move || {
                                let store_identifier = store_identifier.clone();
                                deleting.get().then(|| view! {
                                <ConfirmDialog
                                    title="Delete this product?".to_string()
                                    confirm_label="Delete product".to_string()
                                    danger=true
                                    on_confirm=delete
                                    on_close=Callback::new(move |_| deleting.set(false))
                                >
                                    <p>"This deletes "<code>{store_identifier.clone()}</code>" from FullRevenue. It cannot be undone. The product stays in the store."</p>
                                </ConfirmDialog>
                            })}}
                            {move || attaching.get().then(|| view! {
                                <AttachEntitlementDialog
                                    product=product_for_attach.clone()
                                    entitlements=entitlements.get()
                                    on_attach=attach_product
                                    on_close=Callback::new(move |_| attaching.set(false))
                                />
                            })}
                            {move || detaching.get().map(|detached| view! {
                                <ConfirmDialog
                                    title="Detach from this entitlement?".to_string()
                                    confirm_label="Detach".to_string()
                                    danger=true
                                    on_confirm={
                                        let detach = detached.clone();
                                        let product_id = product_id_for_detach.clone();
                                        Callback::new(move |_| detach_product.run((detach.id.clone(), product_id.clone())))
                                    }
                                    on_close=Callback::new(move |_| detaching.set(None))
                                >
                                    <p>"The product stops unlocking this entitlement. The change is retroactive: customers who bought only this product lose that access."</p>
                                </ConfirmDialog>
                            })}
                        </>
                    }.into_any()
                })}
            </div>
        </Shell>
    }
}

#[component]
fn EditProductDialog(
    project_id: String,
    product: Product,
    app: Option<App>,
    on_close: Callback<()>,
    on_saved: Callback<()>,
) -> impl IntoView {
    let name = RwSignal::new(product.display_name.clone().unwrap_or_default());
    let kind = RwSignal::new(product.kind.clone());
    let duration = RwSignal::new(
        product
            .subscription
            .as_ref()
            .and_then(|subscription| subscription.duration.clone())
            .unwrap_or_else(|| "P1M".to_string()),
    );
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let close = on_close;
    let save = Callback::new({
        let project = project_id;
        let id = product.id.clone();
        move |()| {
            if busy.get_untracked() {
                return;
            }
            busy.set(true);
            error.set(None);
            let project = project.clone();
            let id = id.clone();
            let name = name.get_untracked().trim().to_string();
            let kind = kind.get_untracked();
            let duration = duration.get_untracked();
            spawn_local(async move {
                let body = serde_json::json!({
                    "display_name": name,
                    "type": kind,
                    "subscription": if kind == "subscription" { serde_json::json!({ "duration": duration }) } else { serde_json::Value::Null },
                });
                match api::post::<Product, _>(&format!("{}/products/{}", v2(&project), id), &body)
                    .await
                {
                    Ok(_) => on_saved.run(()),
                    Err(failure) => {
                        error.set(Some(failure.message));
                        busy.set(false);
                    }
                }
            });
        }
    });
    let save_button = save;
    let footer = view! {
        <button type="button" class="btn btn-line" on:click=move |_| close.run(())>"Cancel"</button>
        <button type="button" class="btn btn-dark" disabled=move || busy.get() on:click=move |_| save_button.run(())>{move || if busy.get() { "Saving…" } else { "Save" }}</button>
    }.into_any();
    view! {
        <Dialog title="Edit product".to_string() footer=footer on_close=on_close>
            <form style="display: flex; flex-direction: column; gap: 14px" on:submit=move |event: web_sys::SubmitEvent| { event.prevent_default(); save.run(()); } novalidate id="edit-product">
                <div class="field">
                    <label for="ep-sid">"Store identifier"</label>
                    <input id="ep-sid" class="input mono" value=product.store_identifier.clone() disabled />
                    <span class="hint">"Store identifiers cannot be changed. Create a new product instead."</span>
                </div>
                <div class="field">
                    <label for="ep-name">"Display name"</label>
                    <input id="ep-name" class="input" autofocus prop:value=move || name.get() on:input=move |event| name.set(event_target_value(&event)) />
                    <span class="hint">"Leave empty to show the store identifier."</span>
                </div>
                <div class="field">
                    <span class="cat-flabel" id="ptype-l">"Type"</span>
                    <div class="cat-radios" role="radiogroup" aria-labelledby="ptype-l">
                        {[("subscription", "Subscription", "Renews automatically every period."), ("consumable", "Consumable", "Bought again and again, e.g. coins."), ("non_consumable", "Non-consumable", "Bought once, owned forever, e.g. lifetime access.")].iter().map(|(value, label, help)| {
                            let value = value.to_string();
                            let checked_value = value.clone();
                            view! {
                                <label><input type="radio" name="ptype" value=value.clone() checked=kind.get_untracked() == value on:change=move |_| kind.set(checked_value.clone()) />{*label}<span>{*help}</span></label>
                            }
                        }).collect_view()}
                    </div>
                </div>
                {move || (kind.get() == "subscription").then(|| view! {
                    <div class="field">
                        <label for="ep-dur">"Duration"</label>
                        <select id="ep-dur" class="select" prop:value=move || duration.get() on:change=move |event| duration.set(event_target_value(&event))>
                            {[("P1W", "Weekly"), ("P1M", "Monthly"), ("P2M", "2 months"), ("P3M", "3 months"), ("P6M", "6 months"), ("P1Y", "Yearly")].iter().map(|(value, label)| view! {
                                <option value=*value>{format!("{} ({})", label, value)}</option>
                            }).collect_view()}
                        </select>
                    </div>
                })}
                {error.get().map(|message| view! { <div class="banner err" role="alert">{message}</div> })}
                {app.filter(|app| app.kind == "test_store").map(|_| view! {
                    <p class="hint">"Test Store prices are edited from the product editor and the Test Store price field in the API."</p>
                })}
            </form>
        </Dialog>
    }
}

#[component]
fn AttachEntitlementDialog(
    product: Product,
    entitlements: Vec<Entitlement>,
    on_attach: Callback<(String, String)>,
    on_close: Callback<()>,
) -> impl IntoView {
    let available = entitlements
        .into_iter()
        .filter(|entitlement| {
            !entitlement
                .products
                .as_ref()
                .map(|page| page.items.iter().any(|item| item.id == product.id))
                .unwrap_or(false)
        })
        .collect::<Vec<_>>();
    let selected = RwSignal::new(
        available
            .first()
            .map(|entitlement| entitlement.id.clone())
            .unwrap_or_default(),
    );
    let product_id = product.id.clone();
    let close = on_close;
    let footer = view! {
        <button type="button" class="btn btn-line" on:click=move |_| close.run(())>"Cancel"</button>
        <button type="button" class="btn btn-dark" disabled=move || selected.get().is_empty() on:click=move |_| on_attach.run((selected.get_untracked(), product_id.clone()))>"Attach"</button>
    }.into_any();
    view! {
        <Dialog title="Attach to an entitlement".to_string() footer=footer on_close=on_close>
            <p class="cat-lead">"Customers who buy this product get the entitlement, including past purchasers."</p>
            {if available.is_empty() {
                view! { <p class="cat-note">"Every entitlement already includes this product. Create a new entitlement on the Entitlements page."</p> }.into_any()
            } else {
                view! {
                    <div class="field">
                        <label for="ae-ent">"Entitlement"</label>
                        <select id="ae-ent" class="select" prop:value=move || selected.get() on:change=move |event| selected.set(event_target_value(&event))>
                            {available.iter().map(|entitlement| view! {
                                <option value=entitlement.id.clone()>{entitlement.lookup_key.clone()}" · "{entitlement.display_name.clone()}</option>
                            }).collect_view()}
                        </select>
                    </div>
                }.into_any()
            }}
        </Dialog>
    }
}
