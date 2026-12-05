//! Offerings list, ported from `apps/dashboard/src/pages/catalog/Offerings.tsx`: the default
//! offering bar, the active/all/inactive filter, the table (identifier with the gold Default tag,
//! display name, package count, created, row actions) and the empty, loading and error states.

use leptos::prelude::*;
use leptos_router::hooks::{use_navigate, use_params_map};
use leptos_router::NavigateOptions;
use wasm_bindgen_futures::spawn_local;

use crate::api;
use crate::components::ui::{Menu, MenuItem, PageHead, Tag};
use crate::fmt;
use crate::pages::catalog::{
    catalog_crumbs, count, default_tag, list_all, load_error, loading_rows, v2, App,
    CreateWithAiDialog, NewMenu, Offering, Product,
};
use crate::pages::shell::Shell;

#[component]
pub fn OfferingsPage() -> impl IntoView {
    let params = use_params_map();
    view! {
        {move || {
            let id = params.read().get("id").unwrap_or_default();
            view! { <Offerings project_id=id /> }
        }}
    }
}

#[component]
fn Offerings(project_id: String) -> impl IntoView {
    let offerings = RwSignal::new(None::<Vec<Offering>>);
    let products = RwSignal::new(Vec::<Product>::new());
    let apps = RwSignal::new(Vec::<App>::new());
    let error = RwSignal::new(None::<String>);
    let reload = RwSignal::new(0_u32);
    let filter = RwSignal::new("active");
    let with_ai = RwSignal::new(false);
    let goto = RwSignal::new(None::<String>);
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
        offerings.set(None);
        error.set(None);
        spawn_local(async move {
            match list_all::<Offering>(&format!("{base}/offerings?expand=items.package.product"))
                .await
            {
                Ok(list) => offerings.set(Some(list)),
                Err(failure) => error.set(Some(failure.message)),
            }
        });
        let base = project.clone();
        spawn_local(async move {
            if let Ok(list) = list_all::<Product>(&format!(
                "{base}/products?expand=items.indicative_price&expand=items.store_details"
            ))
            .await
            {
                products.set(list);
            }
        });
        let base = project.clone();
        spawn_local(async move {
            if let Ok(list) = list_all::<App>(&format!("{base}/apps")).await {
                apps.set(list);
            }
        });
    });

    let base = format!("/projects/{project_for_links}/product-catalog");
    let offerings_new_path = format!("/projects/{project_id}/product-catalog/offerings/new");
    let actions_for = move |offering: &Offering, all: &[Offering]| -> Vec<MenuItem> {
        let path = format!("{}/offerings/{}", v2(&project_for_actions), offering.id);
        let path_default = path.clone();
        let path_archive = format!("{path}/actions/archive");
        let path_unarchive = format!("{path}/actions/unarchive");
        let lookup = offering.lookup_key.clone();
        let is_current = offering.is_current;
        let active = offering.state == "active";
        let default_reason = if is_current {
            Some("Already the default")
        } else if !active {
            Some("Make it active first")
        } else {
            None
        };
        let inactive_reason = if is_current {
            Some("Make another offering the default first")
        } else {
            None
        };
        let _ = (all, lookup);
        vec![
            MenuItem::action("Duplicate", "duplicate", Callback::new(|_| ())),
            MenuItem {
                disabled: default_reason.is_some(),
                hint: default_reason,
                ..MenuItem::action(
                    "Make default",
                    "check",
                    Callback::new(move |_| {
                        let path = path_default.clone();
                        spawn_local(async move {
                            if api::post::<serde_json::Value, _>(
                                &path,
                                &serde_json::json!({ "is_current": true }),
                            )
                            .await
                            .is_ok()
                            {
                                reload.update(|n| *n += 1);
                            }
                        });
                    }),
                )
            },
            if active {
                MenuItem {
                    disabled: inactive_reason.is_some(),
                    hint: inactive_reason,
                    ..MenuItem::action(
                        "Make inactive",
                        "archive",
                        Callback::new(move |_| {
                            let path = path_archive.clone();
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
                }
            } else {
                MenuItem::action(
                    "Make active",
                    "refresh",
                    Callback::new(move |_| {
                        let path = path_unarchive.clone();
                        spawn_local(async move {
                            if api::post::<serde_json::Value, _>(
                                &path,
                                &serde_json::json!({ "unarchive_referenced_entities": true }),
                            )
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
    let actions_for = StoredValue::new(actions_for);

    let retry = Callback::new(move |_| reload.update(|n| *n += 1));
    let crumbs = catalog_crumbs(&project_id, "Offerings", None, None);
    let project_for_ai_dialog = project_for_links.clone();
    let new_path_store = StoredValue::new(offerings_new_path.clone());
    let new_menu = {
        let new_path = offerings_new_path.clone();
        view! {
            <NewMenu
                project_id=project_id.clone()
                what="offering"
                on_scratch=Callback::new(move |_| goto.set(Some(new_path.clone())))
                on_ai=Callback::new(move |_| with_ai.set(true))
            />
        }
    };

    view! {
        <Shell title="Offerings" project_id=project_for_shell crumbs=crumbs>
            <div class="page">
                <PageHead
                    title="Offerings"
                    sub="The set of products your paywall offers. Your app asks the SDK for offerings; it gets the default offering unless a customer has an override."
                    actions=new_menu.into_any()
                />
                {move || {
                    if let Some(message) = error.get() {
                        return load_error(message, retry);
                    }
                    let Some(all) = offerings.get() else {
                        return loading_rows(3, "Loading offerings");
                    };
                    if all.is_empty() {
                        let no_products = products.get().is_empty();
                        return view! {
                            <div class="empty">
                                <h3>"No offerings yet"</h3>
                                <p>
                                    {if no_products {
                                        "Create your first product, then group products into an offering. The SDK shows the default offering on your paywall."
                                    } else {
                                        "Group your products into an offering with one package per plan, such as Monthly and Annual. Your first offering becomes the default the SDK returns."
                                    }}
                                </p>
                                <div class="actions" style="justify-content:center">
                                    {no_products.then(|| view! {
                                        <a class="btn btn-line" href=format!("{base}/products")>"Create a product"</a>
                                    })}
                                    <NewMenu project_id=project_for_links.clone() what="offering" on_scratch=Callback::new(move |_| goto.set(Some(new_path_store.get_value()))) on_ai=Callback::new(move |_| with_ai.set(true)) />
                                </div>
                            </div>
                        }.into_any();
                    }
                    let current = all.iter().find(|offering| offering.is_current && offering.state == "active").cloned();
                    let has_current = current.is_some();
                    let mut rows = all.iter().filter(|offering| filter.get() == "all" || offering.state == filter.get()).cloned().collect::<Vec<_>>();
                    rows.sort_by(|a, b| b.is_current.cmp(&a.is_current).then(a.created_at.total_cmp(&b.created_at)));
                    let count_note = count(rows.len(), "offering", "offerings");
                    let rows_view = rows.iter().map(|offering| {
                        let detail = format!("{base}/offerings/{}", offering.id);
                        let lookup = offering.lookup_key.clone();
                        let row_detail = detail.clone();
                        let menu_items = actions_for.with_value(|actions| actions(offering, &all));
                        let label = format!("Actions for {lookup}");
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
                                    <span class="cat-idc">
                                        <a class="cat-lnk" href=detail.clone() on:click=move |event| event.stop_propagation()>{lookup.clone()}</a>
                                        {offering.is_current.then(default_tag)}
                                        {(offering.state == "inactive").then(|| view! { <Tag>"Inactive"</Tag> })}
                                    </span>
                                </td>
                                <td>{offering.display_name.clone()}</td>
                                <td><span class="num">{count(offering.packages.as_ref().map(|packages| packages.items.len()).unwrap_or(0), "package", "packages")}</span></td>
                                <td><span class="num">{fmt::date(offering.created_at)}</span></td>
                                <td class="amt"><Menu label=label items=menu_items /></td>
                            </tr>
                        }
                    }).collect_view();
                    view! {
                        <>
                            <div class=move || format!("cat-defaultbar{}", if has_current { "" } else { " cat-none" })>
                                <span class="cat-k">"Default offering"</span>
                                {match current.clone() {
                                    Some(offering) => view! {
                                        <>
                                            <a class="cat-v cat-lnk" href=format!("{base}/offerings/{}", offering.id)>
                                                <span class="live"></span>
                                                {offering.lookup_key.clone()}
                                            </a>
                                            <span class="cat-d">"The SDK returns it as " <code>"offerings.current"</code> " to every customer without an override."</span>
                                        </>
                                    }.into_any(),
                                    None => view! {
                                        <span class="cat-d" style="color:var(--fg)">"None. " <code>"offerings.current"</code> " is null in your app until you make an offering the default (row menu → Make default)."</span>
                                    }.into_any(),
                                }}
                            </div>
                            <div class="cat-toolbar">
                                <div class="seg" role="group" aria-label="Filter offerings">
                                    {[("all", "All"), ("active", "Active"), ("inactive", "Inactive")].into_iter().map(|(value, label)| {
                                        view! {
                                            <button type="button" aria-pressed=move || (filter.get() == value).to_string() on:click=move |_| filter.set(value)>{label}</button>
                                        }
                                    }).collect_view()}
                                </div>
                                <span class="cat-note">{count_note}</span>
                            </div>
                            {if rows_view.is_empty() {
                                let (title, text) = if filter.get() == "inactive" {
                                    ("No inactive offerings", "Offerings you make inactive show up here. The SDK does not return them.")
                                } else {
                                    ("No active offerings", "Every offering is inactive. Make one active from the Inactive tab.")
                                };
                                view! {
                                    <div class="empty"><h3>{title}</h3><p>{text}</p></div>
                                }.into_any()
                            } else {
                                view! {
                                    <div class="panel tbl">
                                        <table>
                                            <thead>
                                                <tr>
                                                    <th>"Identifier"</th>
                                                    <th>"Display name"</th>
                                                    <th>"Packages"</th>
                                                    <th>"Created"</th>
                                                    <th class="amt">"Actions"</th>
                                                </tr>
                                            </thead>
                                            <tbody>{rows_view}</tbody>
                                        </table>
                                    </div>
                                }.into_any()
                            }}
                        </>
                    }.into_any()
                }}
            </div>
            {move || with_ai.get().then(|| view! {
                <CreateWithAiDialog
                    project_id=project_for_ai_dialog.clone()
                    what="offering"
                    apps=apps.get()
                    on_close=Callback::new(move |_| with_ai.set(false))
                />
            })}
        </Shell>
    }
}
