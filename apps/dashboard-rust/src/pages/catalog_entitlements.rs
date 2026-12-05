//! Entitlements list, ported from `apps/dashboard/src/pages/catalog/Entitlements.tsx`: the
//! active/all/archived filter, the table (identifier with the Archived tag, display name, product
//! count, created, row actions), the New entitlement dialog and the empty/loading/error states.

use leptos::prelude::*;
use leptos_router::hooks::{use_navigate, use_params_map};
use leptos_router::NavigateOptions;
use wasm_bindgen_futures::spawn_local;

use crate::api;
use crate::components::icons::Icon;
use crate::components::ui::{Dialog, Field, Menu, MenuItem, PageHead, Tag};
use crate::fmt;
use crate::pages::catalog::{
    catalog_crumbs, count, list_all, load_error, loading_rows, v2, Entitlement,
};
use crate::pages::shell::Shell;

#[component]
pub fn EntitlementsPage() -> impl IntoView {
    let params = use_params_map();
    view! {
        {move || {
            let id = params.read().get("id").unwrap_or_default();
            view! { <Entitlements project_id=id /> }
        }}
    }
}

#[component]
fn Entitlements(project_id: String) -> impl IntoView {
    let entitlements = RwSignal::new(None::<Vec<Entitlement>>);
    let error = RwSignal::new(None::<String>);
    let reload = RwSignal::new(0_u32);
    let filter = RwSignal::new("active");
    let creating = RwSignal::new(false);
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
        entitlements.set(None);
        error.set(None);
        spawn_local(async move {
            match list_all::<Entitlement>(&format!("{base}/entitlements?expand=items.product"))
                .await
            {
                Ok(list) => entitlements.set(Some(list)),
                Err(failure) => error.set(Some(failure.message)),
            }
        });
    });

    let base = format!("/projects/{project_for_links}/product-catalog");
    let actions_for = move |entitlement: &Entitlement| -> Vec<MenuItem> {
        let path = format!(
            "{}/entitlements/{}",
            v2(&project_for_actions),
            entitlement.id
        );
        let active = entitlement.state == "active";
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
    let crumbs = catalog_crumbs(&project_id, "Entitlements", None, None);
    let new_button = view! {
        <button type="button" class="btn btn-dark" on:click=move |_| creating.set(true)>
            <Icon name="plus" />
            "New entitlement"
        </button>
    };
    let project_for_dialog = project_id.clone();

    view! {
        <Shell title="Entitlements" project_id=project_for_shell crumbs=crumbs>
            <div class="page">
                <PageHead
                    title="Entitlements"
                    sub="The access levels your app checks, such as pro. Buying any attached product unlocks the entitlement."
                    actions=new_button.into_any()
                />
                {move || {
                    if let Some(message) = error.get() {
                        return load_error(message, retry);
                    }
                    let Some(all) = entitlements.get() else {
                        return loading_rows(3, "Loading entitlements");
                    };
                    if all.is_empty() {
                        return view! {
                            <div class="empty">
                                <h3>"No entitlements yet"</h3>
                                <p>"Create an entitlement for each level of access, such as pro, then attach the products that unlock it. Your app checks customerInfo.entitlements[\"pro\"].isActive."</p>
                                <button type="button" class="btn btn-dark" on:click=move |_| creating.set(true)>
                                    <Icon name="plus" />
                                    "New entitlement"
                                </button>
                            </div>
                        }.into_any();
                    }
                    let mut rows = all.iter().filter(|entitlement| filter.get() == "all" || entitlement.state == filter.get()).cloned().collect::<Vec<_>>();
                    rows.sort_by(|a, b| a.created_at.total_cmp(&b.created_at));
                    let count_note = count(rows.len(), "entitlement", "entitlements");
                    let rows_view = rows.iter().map(|entitlement| {
                        let detail = format!("{base}/entitlements/{}", entitlement.id);
                        let lookup = entitlement.lookup_key.clone();
                        let row_detail = detail.clone();
                        let products = entitlement.products.as_ref().map(|products| products.items.len()).unwrap_or(0);
                        let label = format!("Actions for {lookup}");
                        let menu_items = actions_for(entitlement);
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
                                        {(entitlement.state == "inactive").then(|| view! { <Tag>"Archived"</Tag> })}
                                    </span>
                                </td>
                                <td>{entitlement.display_name.clone()}</td>
                                <td>
                                    <span class=format!("num{}", if products == 0 { " subtle" } else { "" }) title=(products == 0).then_some("No product unlocks this entitlement yet")>
                                        {count(products, "product", "products")}
                                    </span>
                                </td>
                                <td><span class="num">{fmt::date(entitlement.created_at)}</span></td>
                                <td class="amt"><Menu label=label items=menu_items /></td>
                            </tr>
                        }
                    }).collect_view();
                    view! {
                        <>
                            <div class="cat-toolbar">
                                <div class="seg" role="group" aria-label="Filter entitlements">
                                    {[("all", "All"), ("active", "Active"), ("inactive", "Archived")].into_iter().map(|(value, label)| {
                                        view! {
                                            <button type="button" aria-pressed=move || (filter.get() == value).to_string() on:click=move |_| filter.set(value)>{label}</button>
                                        }
                                    }).collect_view()}
                                </div>
                                <span class="cat-note">{count_note}</span>
                            </div>
                            {if rows_view.is_empty() {
                                let title = if filter.get() == "inactive" { "No archived entitlements" } else { "No active entitlements" };
                                view! { <div class="empty"><h3>{title}</h3></div> }.into_any()
                            } else {
                                view! {
                                    <div class="panel tbl">
                                        <table>
                                            <thead>
                                                <tr>
                                                    <th>"Identifier"</th>
                                                    <th>"Display name"</th>
                                                    <th>"Products"</th>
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
            {move || creating.get().then(|| view! {
                <NewEntitlementDialog
                    project_id=project_for_dialog.clone()
                    on_close=Callback::new(move |_| creating.set(false))
                    on_created=Callback::new(move |_| {
                        creating.set(false);
                        reload.update(|n| *n += 1);
                    })
                />
            })}
        </Shell>
    }
}

#[component]
fn NewEntitlementDialog(
    project_id: String,
    on_close: Callback<()>,
    on_created: Callback<()>,
) -> impl IntoView {
    let key = RwSignal::new(String::new());
    let name = RwSignal::new(String::new());
    let key_error = RwSignal::new(None::<String>);
    let name_error = RwSignal::new(None::<String>);
    let form_error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let close = move |_| on_close.run(());
    let submit = {
        let project_id = project_id.clone();
        move |event: web_sys::SubmitEvent| {
            event.prevent_default();
            if busy.get_untracked() {
                return;
            }
            let lookup = key.get_untracked().trim().to_string();
            let display = name.get_untracked().trim().to_string();
            let mut invalid = false;
            if lookup.is_empty() {
                key_error.set(Some("Enter an identifier for the entitlement.".to_string()));
                invalid = true;
            } else if lookup.chars().any(char::is_whitespace) {
                key_error.set(Some("Identifiers cannot contain spaces. Use underscores instead, e.g. black_friday.".to_string()));
                invalid = true;
            } else if lookup.chars().count() > 200 {
                key_error.set(Some("Use 200 characters or fewer.".to_string()));
                invalid = true;
            } else {
                key_error.set(None);
            }
            if display.is_empty() {
                name_error.set(Some(
                    "Enter a display name, such as Pro access.".to_string(),
                ));
                invalid = true;
            } else {
                name_error.set(None);
            }
            if invalid {
                return;
            }
            busy.set(true);
            form_error.set(None);
            let path = format!("{}/entitlements", v2(&project_id));
            spawn_local(async move {
                match api::post::<serde_json::Value, _>(
                    &path,
                    &serde_json::json!({ "lookup_key": lookup, "display_name": display }),
                )
                .await
                {
                    Ok(_) => on_created.run(()),
                    Err(failure) => {
                        if failure.status == 409 {
                            key_error.set(Some("An entitlement with this identifier already exists. Identifiers are unique per project.".to_string()));
                        } else {
                            form_error.set(Some(failure.message));
                        }
                        busy.set(false);
                    }
                }
            });
        }
    };
    view! {
        <Dialog
            title="New entitlement"
            on_close=on_close
            footer=view! {
                <>
                    <button type="button" class="btn btn-line" on:click=close>"Cancel"</button>
                    <button type="submit" form="new-ent" class="btn btn-dark" disabled=move || busy.get()>
                        {move || if busy.get() { "Creating…" } else { "Create entitlement" }}
                    </button>
                </>
            }.into_any()
        >
            <form id="new-ent" on:submit=submit novalidate=true style="display:flex;flex-direction:column;gap:14px">
                <Field label="Identifier" html_for="ne-key" error_view=view! { move || key_error.get().map(|message| view! { <span class="err" role="alert">{message}</span> }) }.into_any() hint="The key your app checks, e.g. customerInfo.entitlements[\"pro\"]. It cannot be changed later.">
                    <input id="ne-key" class="input mono" autofocus=true spellcheck="false" autocomplete="off" placeholder="pro" prop:value=move || key.get() on:input=move |event| { key.set(event_target_value(&event)); key_error.set(None); } />
                </Field>
                <Field label="Display name" html_for="ne-name" error_view=view! { move || name_error.get().map(|message| view! { <span class="err" role="alert">{message}</span> }) }.into_any() hint="A description for your team.">
                    <input id="ne-name" class="input" placeholder="e.g. Pro access" prop:value=move || name.get() on:input=move |event| name.set(event_target_value(&event)) />
                </Field>
                {move || form_error.get().map(|message| view! { <div class="banner err" role="alert">{message}</div> })}
            </form>
        </Dialog>
    }
}
