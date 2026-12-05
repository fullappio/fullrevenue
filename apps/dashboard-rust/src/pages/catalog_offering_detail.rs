//! Offering detail (/projects/:id/product-catalog/offerings/:offeringId), ported from
//! `apps/dashboard/src/pages/catalog/OfferingDetail.tsx`: head facts, the Packages and Metadata
//! tabs, per-app product rows, the metadata JSON editor and the REST API identifier.

use leptos::prelude::*;
use leptos_router::hooks::{use_navigate, use_params_map};
use leptos_router::NavigateOptions;
use wasm_bindgen_futures::spawn_local;

use crate::api;
use crate::components::icons::Icon;
use crate::components::ui::{Copy, EmptyState, Menu, MenuItem, Tag};
use crate::fmt;
use crate::pages::catalog::{
    default_tag, list_all, load_error, loading_rows, metadata_text, package_label, parse_metadata,
    v2, App, Offering,
};
use crate::pages::catalog::{MetadataEditor, ProductCell};
use crate::pages::lifecycle_ui::Tabs;
use crate::pages::settings_ui::ConfirmDialog;
use crate::pages::setup_ui::KeyValue;
use crate::pages::shell::Shell;

#[component]
pub fn OfferingDetailPage() -> impl IntoView {
    let params = use_params_map();
    let project = move || params.read().get("id").unwrap_or_default();
    let offering = move || params.read().get("offering_id").unwrap_or_default();
    view! {
        <OfferingDetail
            project_id=Signal::derive(project)
            offering_id=Signal::derive(offering)
        />
    }
}

#[component]
fn OfferingDetail(project_id: Signal<String>, offering_id: Signal<String>) -> impl IntoView {
    let offering = RwSignal::new(None::<Offering>);
    let apps = RwSignal::new(Vec::<App>::new());
    let error = RwSignal::new(None::<String>);
    let reload = RwSignal::new(0_u32);
    let tab = RwSignal::new("packages".to_string());
    let deleting = RwSignal::new(false);
    let navigate = use_navigate();

    let project_for_load = project_id;
    let offering_for_load = offering_id;
    Effect::new(move |_| {
        let _ = reload.get();
        let project = project_for_load.get();
        let id = offering_for_load.get();
        if project.is_empty() || id.is_empty() {
            return;
        }
        let url = format!(
            "{}/offerings/{}?expand=package.product",
            v2(&project),
            crate::fmt::encode_uri_component(&id)
        );
        spawn_local(async move {
            match api::get::<Offering>(&url).await {
                Ok(answer) => {
                    error.set(None);
                    offering.set(Some(answer));
                }
                Err(failure) => error.set(Some(failure.message)),
            }
        });
        spawn_local(async move {
            if let Ok(list) = list_all::<App>(&format!("{}/apps", v2(&project))).await {
                apps.set(list);
            }
        });
    });

    let project_for_shell = project_id.get_untracked();
    let project_for_crumbs = project_for_shell.clone();
    let project_for_links = project_for_shell.clone();
    let project_for_actions = project_for_shell.clone();
    let crumb_view = {
        let project = project_for_crumbs;
        let current = move || {
            offering
                .get()
                .map(|offering| offering.lookup_key)
                .unwrap_or_else(|| "…".to_string())
        };
        view! {
            <>
                <a class="cat-crumb-up" href=format!("/projects/{project}/product-catalog/offerings")>"Product catalog"</a>
                <span class="cat-crumb-up">"/"</span>
                " "
                <a class="cat-crumb" href=format!("/projects/{project}/product-catalog/offerings")>"Offerings"</a>
                <span>"/"</span>
                <b class="cat-crumb-cur" title=current>{current}</b>
            </>
        }
        .into_any()
    };

    let project_for_delete = project_id;
    let offering_for_delete = offering_id;
    let navigate_for_delete = navigate.clone();
    let delete = Callback::new(move |()| {
        let project = project_for_delete.get_untracked();
        let id = offering_for_delete.get_untracked();
        let navigate = navigate_for_delete.clone();
        spawn_local(async move {
            let _ = api::delete::<serde_json::Value>(&format!(
                "{}/offerings/{}",
                v2(&project),
                crate::fmt::encode_uri_component(&id)
            ))
            .await;
            navigate(
                &format!("/projects/{project}/product-catalog/offerings"),
                NavigateOptions::default(),
            );
        });
        deleting.set(false);
    });
    let project_for_menu = project_for_actions.clone();
    let menu_items = move || {
        let Some(current) = offering.get() else {
            return Vec::new();
        };
        let project_dup = project_for_menu.clone();
        let project_default = project_for_menu.clone();
        let project_state = project_for_menu.clone();
        let id = current.id.clone();
        let id_default = id.clone();
        let id_state = id.clone();
        let lookup = current.lookup_key.clone();
        let display_name = current.display_name.clone();
        let active = current.state == "active";
        let is_current = current.is_current;
        vec![
            MenuItem::action(
                "Duplicate",
                "duplicate",
                Callback::new(move |_| {
                    let project = project_dup.clone();
                    let lookup = lookup.clone();
                    let display_name = display_name.clone();
                    spawn_local(async move {
                        let body = serde_json::json!({ "lookup_key": format!("{lookup}_copy"), "display_name": display_name });
                        let _ =
                            api::post::<Offering, _>(&format!("{}/offerings", v2(&project)), &body)
                                .await;
                    });
                }),
            ),
            MenuItem {
                disabled: is_current || !active,
                hint: if is_current {
                    Some("Already the default")
                } else if !active {
                    Some("Make it active first")
                } else {
                    None
                },
                ..MenuItem::action(
                    "Make default",
                    "check",
                    Callback::new(move |_| {
                        let project = project_default.clone();
                        let id = id_default.clone();
                        spawn_local(async move {
                            let _ = api::post::<serde_json::Value, _>(
                                &format!("{}/offerings/{}", v2(&project), id),
                                &serde_json::json!({ "is_current": true }),
                            )
                            .await;
                        });
                    }),
                )
            },
            if active {
                MenuItem::action(
                    "Make inactive",
                    "archive",
                    Callback::new(move |_| {
                        let project = project_state.clone();
                        let id = id_state.clone();
                        spawn_local(async move {
                            let _ = api::post::<serde_json::Value, _>(
                                &format!("{}/offerings/{}/actions/archive", v2(&project), id),
                                &serde_json::json!({}),
                            )
                            .await;
                        });
                    }),
                )
            } else {
                MenuItem::action(
                    "Make active",
                    "refresh",
                    Callback::new(move |_| {
                        let project = project_state.clone();
                        let id = id_state.clone();
                        spawn_local(async move {
                            let _ = api::post::<serde_json::Value, _>(
                                &format!("{}/offerings/{}/actions/unarchive", v2(&project), id),
                                &serde_json::json!({ "unarchive_referenced_entities": true }),
                            )
                            .await;
                        });
                    }),
                )
            },
        ]
    };
    let _ = project_for_links;

    view! {
        <Shell title="Offering" project_id=project_for_shell crumbs=crumb_view>
            <div class="page cat-detail">
                {move || error.get().map(|message| load_error(message, Callback::new(move |_| reload.update(|value| *value += 1))))}
                {move || (offering.get().is_none() && error.get().is_none()).then(|| loading_rows(5, "Loading offering"))}
                {move || offering.get().map(|current| {
                    let project = project_for_actions.clone();
                    let packages = current
                        .packages
                        .as_ref()
                        .map(|page| {
                            let mut items = page.items.clone();
                            items.sort_by(|a, b| a.position.partial_cmp(&b.position).unwrap_or(std::cmp::Ordering::Equal));
                            items
                        })
                        .unwrap_or_default();
                    let apps_now = apps.get();
                    let app_ids = {
                        let mut ids = apps_now.iter().map(|app| app.id.clone()).collect::<Vec<_>>();
                        for package in &packages {
                            for item in package.products.as_ref().map(|page| page.items.clone()).unwrap_or_default() {
                                if !ids.contains(&item.product.app_id) {
                                    ids.push(item.product.app_id.clone());
                                }
                            }
                        }
                        ids
                    };
                    let project_for_head = project.clone();
                    let lookup = current.lookup_key.clone();
                    let display_name = current.display_name.clone();
                    let state = current.state.clone();
                    let created = current.created_at;
                    let paywall = current.paywall_id.clone();
                    let id = current.id.clone();
                    let id_for_add = id.clone();
                    let project_for_edit = project.clone();
                    view! {
                        <>
                            <div class="head">
                                <div class="cat-titlerow">
                                    <h1>{lookup.clone()}</h1>
                                    {current.is_current.then(default_tag)}
                                    {(state == "inactive").then(|| view! { <Tag>"Inactive"</Tag> })}
                                </div>
                                <div class="actions">
                                    <Menu label="More actions".to_string() items=menu_items() />
                                    <button type="button" class="btn btn-danger" on:click=move |_| deleting.set(true)><Icon name="trash" />"Delete"</button>
                                    <a class="btn btn-dark" href=format!("/projects/{project_for_edit}/product-catalog/offerings/{}/edit", id.clone())><Icon name="edit" />"Edit"</a>
                                </div>
                            </div>
                            {if current.is_current {
                                view! {
                                    <div class="cat-defaultbar"><span class="live"></span><span class="cat-d" style="color: var(--fg-2)">"This is the "<b style="color: var(--fg)">"default offering"</b>". The SDK returns it as "<code>"offerings.current"</code>" to every customer without an override."</span></div>
                                }.into_any()
                            } else if state == "active" {
                                view! {
                                    <div class="cat-note">"Apps get this offering with "<code>{format!("offerings[\"{lookup}\"]")}</code>". It is not the default."</div>
                                }.into_any()
                            } else {
                                ().into_any()
                            }}
                            <KeyValue rows=vec![
                                ("Identifier".to_string(), view! { <Copy value=lookup.clone() /> }.into_any()),
                                ("Display name".to_string(), view! { {display_name.clone()} }.into_any()),
                                ("Status".to_string(), view! {
                                    {if state == "active" { view! { <Tag tone="up">"Active"</Tag> }.into_any() } else { view! { <Tag>"Inactive"</Tag> }.into_any() }}
                                }.into_any()),
                                ("Created".to_string(), view! { <span class="mono">{fmt::date_time(created)}</span> }.into_any()),
                                ("Paywall".to_string(), view! {
                                    {match paywall.clone() {
                                        Some(paywall) => view! { <a href=format!("/projects/{project_for_head}/paywalls/{paywall}")>"Edit paywall"</a> }.into_any(),
                                        None => view! { <a href=format!("/projects/{project_for_head}/paywalls/templates")>"Create a paywall"</a> }.into_any(),
                                    }}
                                }.into_any()),
                                ("Web purchase link".to_string(), view! { <a href=format!("/projects/{project_for_head}/web")>"Purchase links on the Web page"</a> }.into_any()),
                                ("Targeting".to_string(), view! { <a href=format!("/projects/{project_for_head}/targeting")>"Targeting rules"</a> }.into_any()),
                            ] />
                            <Tabs
                                label="Offering sections".to_string()
                                id_base="od".to_string()
                                value=Signal::derive(move || tab.get())
                                tabs=vec![("packages".to_string(), "Packages".to_string()), ("metadata".to_string(), "Metadata".to_string())]
                                on_change=Callback::new(move |value| tab.set(value))
                            />
                            {move || if tab.get() == "packages" {
                                view! {
                                    <div role="tabpanel" id="od-packages-panel" aria-labelledby="od-packages" class="cat-pkgs">
                                        <p class="cat-lead">"Packages set which product each app offers. An app only sees packages that have a product for it."</p>
                                        {if packages.is_empty() {
                                            view! {
                                                <EmptyState
                                                    title="No packages"
                                                    text="The SDK returns this offering with no packages. Add a package for each plan you sell."
                                                    action=view! { <a class="btn btn-dark" href=format!("/projects/{project}/product-catalog/offerings/{id_for_add}/edit")><Icon name="plus" />"Add packages"</a> }.into_any()
                                                />
                                            }.into_any()
                                        } else {
                                            packages.iter().map(|package| {
                                                let items = package.products.as_ref().map(|page| page.items.clone()).unwrap_or_default();
                                                let app_ids = app_ids.clone();
                                                let apps_now = apps_now.clone();
                                                let base = format!("/projects/{project}/product-catalog");
                                                view! {
                                                    <section class="cat-pkg cat-pkg-view" aria-label=format!("Package {}", package.lookup_key)>
                                                        <div class="cat-nm">{package.display_name.clone()}</div>
                                                        <div class="cat-pid">{package.lookup_key.clone()}<span class="subtle">" · "{package_label(&package.lookup_key)}</span></div>
                                                        {items.is_empty().then(|| view! { <p class="cat-note" style="margin: 8px 0 0">"No products are attached to this package, so no app shows it."</p> })}
                                                        {(!items.is_empty()).then(|| view! {
                                                            <ul>
                                                                {app_ids.iter().map(|app_id| {
                                                                    let app = apps_now.iter().find(|app| &app.id == app_id).cloned();
                                                                    let products = items.iter().filter(|item| &item.product.app_id == app_id).cloned().collect::<Vec<_>>();
                                                                    view! {
                                                                        <li>
                                                                            {match app.clone() { Some(app) => view! { <crate::pages::catalog::AppName app=app /> }.into_any(), None => view! { <span class="subtle">"Deleted app"</span> }.into_any() }}
                                                                            {if products.is_empty() {
                                                                                view! { <span class="cat-miss">"No product. "{app.map(|app| app.name).unwrap_or_else(|| "This app".to_string())}" does not show this package."</span> }.into_any()
                                                                            } else {
                                                                                view! {
                                                                                    <span style="display: flex; flex-direction: column; gap: 4px">
                                                                                        {products.into_iter().map(|item| {
                                                                                            let product = item.product.clone();
                                                                                            let eligibility = item.eligibility_criteria.clone();
                                                                                            let inactive = product.state == "inactive";
                                                                                            view! {
                                                                                                <span style="display: flex; gap: 8px; align-items: center">
                                                                                                    <ProductCell product=product.clone() to=format!("{base}/products/{}", product.id) />
                                                                                                    {(eligibility != "all").then(|| view! { <Tag tone="info">{if eligibility == "google_sdk_lt_6" { "SDK < 6" } else { "SDK ≥ 6" }}</Tag> })}
                                                                                                    {inactive.then(|| view! { <Tag>"Inactive"</Tag> })}
                                                                                                </span>
                                                                                            }
                                                                                        }).collect_view()}
                                                                                    </span>
                                                                                }.into_any()
                                                                            }}
                                                                        </li>
                                                                    }
                                                                }).collect_view()}
                                                            </ul>
                                                        })}
                                                    </section>
                                                }
                                            }).collect_view().into_any()
                                        }}
                                    </div>
                                }.into_any()
                            } else {
                                view! {
                                    <div role="tabpanel" id="od-metadata-panel" aria-labelledby="od-metadata">
                                        <MetadataPanel project_id=project.clone() offering=current.clone() on_saved=Callback::new(move |_| reload.update(|value| *value += 1)) />
                                    </div>
                                }.into_any()
                            }}
                            <div class="cat-apiid"><b>"REST API identifier"</b><Copy value=id.clone() /></div>
                            {move || deleting.get().then(|| view! {
                                <ConfirmDialog
                                    title=format!("Delete {}?", lookup)
                                    confirm_label="Delete offering".to_string()
                                    danger=true
                                    on_confirm=delete
                                    on_close=Callback::new(move |_| deleting.set(false))
                                >
                                    <p>"This deletes the offering and its packages. Products and entitlements stay. It cannot be undone."</p>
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
fn MetadataPanel(project_id: String, offering: Offering, on_saved: Callback<()>) -> impl IntoView {
    let saved = metadata_text(offering.metadata.as_ref());
    let text = RwSignal::new(saved.clone());
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let project = project_id;
    let id = offering.id;
    let save = {
        let saved = saved.clone();
        move || {
            if busy.get_untracked() || text.get_untracked() == saved {
                return;
            }
            match parse_metadata(&text.get_untracked()) {
                Err(message) => error.set(Some(message)),
                Ok(value) => {
                    busy.set(true);
                    error.set(None);
                    let project = project.clone();
                    let id = id.clone();
                    let value = value.clone();
                    spawn_local(async move {
                        let body = serde_json::json!({ "metadata": value });
                        match api::post::<Offering, _>(
                            &format!("{}/offerings/{}", v2(&project), id),
                            &body,
                        )
                        .await
                        {
                            Ok(_) => on_saved.run(()),
                            Err(failure) => error.set(Some(failure.message)),
                        }
                        busy.set(false);
                    });
                }
            }
        }
    };
    let save = std::rc::Rc::new(save);
    let save_button = save.clone();
    view! {
        <div style="display: flex; flex-direction: column; gap: 12px">
            <MetadataEditor id="od-meta".to_string() value=Signal::derive(move || text.get()) error=Signal::derive(move || error.get()) on_change=Callback::new(move |value| { text.set(value); error.set(None); }) />
            <div class="actions" style="justify-content: flex-end">
                <button type="button" class="btn btn-line" disabled={
                    let saved = saved.clone();
                    move || busy.get() || text.get() == saved
                } on:click={
                    let saved = saved.clone();
                    move |_| { text.set(saved.clone()); error.set(None); }
                }>"Reset"</button>
                <button type="button" class="btn btn-dark" disabled=move || busy.get() || text.get() == saved || parse_metadata(&text.get()).is_err() on:click=move |_| save_button()>{move || if busy.get() { "Saving…" } else { "Save metadata" }}</button>
            </div>
        </div>
    }
}
