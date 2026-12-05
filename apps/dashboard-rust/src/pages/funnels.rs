//! Funnels and purchase links, ported from `apps/dashboard/src/pages/web/Funnels.tsx`: the funnel
//! list and empty state with the three ways to start a funnel, the purchase-link list and the
//! create/edit dialog. The funnel builder itself is a later block.

use leptos::prelude::*;
use leptos_router::hooks::{use_navigate, use_params_map};
use leptos_router::NavigateOptions;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::spawn_local;

use crate::api;
use crate::components::icons::Icon;
use crate::components::ui::{Dialog, Menu, MenuItem, PageHead, Tag};
use crate::fmt;
use crate::pages::catalog::{self, Offering};
use crate::pages::funnel_builder::FunnelBuilderPage;
use crate::pages::settings_bits::CopyButton;
use crate::pages::settings_ui::ConfirmDialog;
use crate::pages::shell::Shell;
use crate::pages::web_lib::{
    self, api_error, date_input, end_of_day, FunnelAi, FunnelSummary, PurchaseLink, WebDiscount,
    WebOverview,
};
use crate::pages::web_ui::Pictogram;

#[component]
pub fn FunnelsPage() -> impl IntoView {
    let params = use_params_map();
    view! {
        {move || {
            let read = params.read();
            let project = read.get("id").unwrap_or_default();
            let funnel = read.get("funnel_id");
            drop(read);
            if funnel.is_some() {
                view! { <FunnelBuilderPage /> }.into_any()
            } else {
                view! { <Funnels project_id=project /> }.into_any()
            }
        }}
    }
}

#[component]
fn Funnels(project_id: String) -> impl IntoView {
    let funnels = RwSignal::new(None::<Vec<FunnelSummary>>);
    let funnels_error = RwSignal::new(None::<String>);
    let links = RwSignal::new(None::<Vec<PurchaseLink>>);
    let links_error = RwSignal::new(None::<String>);
    let ai = RwSignal::new(None::<FunnelAi>);
    let web = RwSignal::new(None::<WebOverview>);
    let reload = RwSignal::new(0_u32);
    let start = RwSignal::new(None::<String>);
    let link_dialog = RwSignal::new(None::<Option<PurchaseLink>>);
    let navigate = use_navigate();

    let project_for_load = project_id.clone();
    Effect::new(move |_| {
        let _ = reload.get();
        let project = project_for_load.clone();
        funnels.set(None);
        links.set(None);
        funnels_error.set(None);
        links_error.set(None);
        spawn_local(async move {
            if let Ok(items) = web_lib::funnels(&project).await {
                funnels.set(Some(items));
            } else {
                funnels_error.set(Some("The funnels could not be loaded.".to_string()));
            }
        });
        let project = project_for_load.clone();
        spawn_local(async move {
            match web_lib::purchase_links(&project).await {
                Ok(items) => links.set(Some(items)),
                Err(failure) => links_error.set(Some(failure.message)),
            }
        });
        let project = project_for_load.clone();
        spawn_local(async move {
            if let Ok(answer) = web_lib::funnel_ai(&project).await {
                ai.set(Some(answer));
            }
        });
        let project = project_for_load.clone();
        spawn_local(async move {
            if let Ok(answer) = web_lib::overview(&project).await {
                web.set(Some(answer));
            }
        });
    });

    let project_for_shell = project_id.clone();
    let project_for_funnel_dialog = project_id.clone();
    let project_for_link_dialog = project_id.clone();
    let project_for_funnel_rows = project_id.clone();
    let project_for_links = project_id.clone();
    let project_for_create = project_id.clone();

    view! {
        <Shell title="Funnels and Purchase Links" project_id=project_for_shell>
            <div class="page">
                <PageHead title="Funnels and Purchase Links" sub="Sell on the web with checkout pages FullRevenue hosts on your Stripe account. Build a multi-step web-to-app funnel, or share a simple checkout link for any offering." />
                {move || web.get().map(|web| web.providers.is_empty().then(|| view! {
                    <div class="banner warn" role="status">
                        <Icon name="warn" />
                        <span style="flex: 1">"Connect Stripe before your pages can take payments."</span>
                        <a class="btn btn-line" href=format!("/projects/{project_for_create}/web")>"Set up web payments"</a>
                    </div>
                }))}
                <div class="group-h wb-group">
                    <div><h2>"Funnels"</h2><p>"Multi-step web-to-app flows that turn web visitors into paying customers."</p></div>
                    {move || funnels.get().map(|items| (!items.is_empty()).then(|| view! {
                        <CreateFunnelMenu ai_available=ai.get().map(|ai| ai.available).unwrap_or(false) on_start=Callback::new(move |value| start.set(Some(value))) />
                    }))}
                </div>
                {move || funnels_error.get().map(|message| view! {
                    <div class="banner err" role="alert">"Funnels could not be loaded: "{message}</div>
                })}
                {move || (funnels.get().is_none() && funnels_error.get().is_none()).then(|| view! {
                    <div class="panel pb subtle">"Loading…"</div>
                })}
                {move || funnels.get().map(|items| {
                    if items.is_empty() {
                        let ai_available = ai.get().map(|ai| ai.available).unwrap_or(false);
                        return view! {
                            <section class="panel wb-empty" aria-label="Create a funnel">
                                <div class="wb-empty-h">
                                    <Pictogram kind="funnel" />
                                    <h3>"No funnels yet"</h3>
                                    <p>"Build a multi-step web-to-app flow: a few questions, an email, your offer, and a page that opens the app."</p>
                                    <CreateFunnelMenu ai_available=ai_available on_start=Callback::new(move |value| start.set(Some(value))) />
                                </div>
                                <div class="wb-feats">
                                    <div><span class="pw-start-i"><Icon name="globe" /></span><h4>"Acquire customers on the web"</h4><p>"Capture attribution from ads, qualify visitors with questions, and take payment before they install your app."</p></div>
                                    <div><span class="pw-start-i"><Icon name="spark" /></span><h4>"Build with AI and test every step"</h4><p>"Start from a prompt, then edit copy, offers and paths with a live preview of every step."</p></div>
                                    <div><span class="pw-start-i"><Icon name="integrations" /></span><h4>"Keep every signal connected"</h4><p>"Funnel and purchase events go to your webhooks and analytics tools, with the visitor's UTM parameters."</p></div>
                                </div>
                            </section>
                        }.into_any();
                    }
                    let mut items = items;
                    items.sort_by(|a, b| b.updated_at.partial_cmp(&a.updated_at).unwrap_or(std::cmp::Ordering::Equal));
                    let navigate = navigate.clone();
                    view! {
                        <div class="panel tbl">
                            <table aria-label="Funnels">
                                <thead><tr><th>"Name"</th><th>"Status"</th><th>"URL"</th><th class="amt">"Views (30d)"</th><th class="amt">"Purchases (30d)"</th><th>"Updated"</th></tr></thead>
                                <tbody>
                                    {items.into_iter().map(|funnel| {
                                        let path = format!("/projects/{project_for_funnel_rows}/funnels/{}", crate::fmt::encode_uri_component(&funnel.id));
                                        let navigate_click = navigate.clone();
                                        let navigate_key = navigate.clone();
                                        let path_click = path.clone();
                                        let path_key = path.clone();
                                        let published = funnel.status == "published";
                                        view! {
                                            <tr class="row" tabindex="0" on:click=move |_| navigate_click(&path_click, Default::default()) on:keydown=move |event| {
                                                if event.key() == "Enter" {
                                                    navigate_key(&path_key, Default::default());
                                                }
                                            }>
                                                <td><b>{funnel.name.clone()}</b><span class="cellsub">{funnel.steps}" step"{if funnel.steps == 1 { "" } else { "s" }}</span></td>
                                                <td><span class="hrow"><Tag tone=if published { "up" } else { "muted" }>{if published { "Published" } else { "Draft" }}</Tag>{funnel.has_unpublished_changes.then(|| view! { <Tag tone="gold">"Changes"</Tag> })}</span></td>
                                                <td class="url"><span class="hrow" on:click=move |event| event.stop_propagation()><span class="wb-url" title=funnel.url.clone()>{funnel.url.clone()}</span><CopyButton value=funnel.url.clone() label=format!("Copy {} URL", funnel.name) /></span></td>
                                                <td class="amt">{fmt::int(funnel.views_30d.unwrap_or(0) as f64)}</td>
                                                <td class="amt">{fmt::int(funnel.purchases_30d.unwrap_or(0) as f64)}</td>
                                                <td class="subtle">{fmt::ago(funnel.updated_at, js_sys::Date::now())}</td>
                                            </tr>
                                        }
                                    }).collect_view()}
                                </tbody>
                            </table>
                        </div>
                    }.into_any()
                })}
                <div class="group-h wb-group">
                    <div><h2>"Purchase Links"</h2><p>"A checkout link for any offering: the quickest way to start taking payments on the web."</p></div>
                    {move || links.get().map(|items| (!items.is_empty()).then(|| view! {
                        <button type="button" class="btn btn-dark" on:click=move |_| link_dialog.set(Some(None))><Icon name="plus" />"Create purchase link"</button>
                    }))}
                </div>
                {move || links_error.get().map(|message| view! {
                    <div class="banner err" role="alert">"Purchase links could not be loaded: "{message}</div>
                })}
                {move || (links.get().is_none() && links_error.get().is_none()).then(|| view! {
                    <div class="panel pb subtle">"Loading…"</div>
                })}
                {move || links.get().map(|items| {
                    if items.is_empty() {
                        return view! {
                            <section class="panel wb-empty" aria-label="Create a purchase link">
                                <div class="wb-empty-h">
                                    <Pictogram kind="link" />
                                    <h3>"No purchase links yet"</h3>
                                    <p>"Pick an offering and get a link to a hosted checkout with its packages. Add "<code>"?app_user_id="</code>" to buy for a signed-in user."</p>
                                    <button type="button" class="btn btn-dark" on:click=move |_| link_dialog.set(Some(None))><Icon name="plus" />"Create purchase link"</button>
                                </div>
                            </section>
                        }.into_any();
                    }
                    let mut items = items;
                    items.sort_by(|a, b| b.created_at.partial_cmp(&a.created_at).unwrap_or(std::cmp::Ordering::Equal));
                    view! { <LinksTable project_id=project_for_links.clone() rows=items on_edit=Callback::new(move |link| link_dialog.set(Some(Some(link)))) reload=reload /> }.into_any()
                })}
            </div>
            {move || start.get().map(|value| view! {
                <NewFunnelDialog project_id=project_for_funnel_dialog.clone() start=value on_saved=Callback::new(move |_| { start.set(None); reload.update(|value| *value += 1); }) on_close=Callback::new(move |_| start.set(None)) />
            })}
            {move || link_dialog.get().map(|link| view! {
                <LinkDialog project_id=project_for_link_dialog.clone() link=link on_saved=Callback::new(move |_| { link_dialog.set(None); reload.update(|value| *value += 1); }) on_close=Callback::new(move |_| link_dialog.set(None)) />
            })}
        </Shell>
    }
}

#[component]
fn CreateFunnelMenu(ai_available: bool, on_start: Callback<String>) -> impl IntoView {
    let open = RwSignal::new(false);
    let container = NodeRef::<leptos::html::Span>::new();
    let outside = move |event: web_sys::MouseEvent| {
        if !open.get_untracked() {
            return;
        }
        let inside = container
            .get_untracked()
            .zip(event.target())
            .map(|(element, target)| {
                element.contains(Some(target.unchecked_ref::<web_sys::Node>()))
            })
            .unwrap_or(false);
        if !inside {
            open.set(false);
        }
    };
    let handle = window_event_listener(leptos::ev::mousedown, outside);
    on_cleanup(move || handle.remove());
    let escape =
        window_event_listener(leptos::ev::keydown, move |event: web_sys::KeyboardEvent| {
            if event.key() == "Escape" {
                open.set(false);
            }
        });
    on_cleanup(move || escape.remove());
    view! {
        <span node_ref=container style="position: relative; display: inline-flex">
            <button type="button" class="btn btn-dark" aria-haspopup="menu" aria-expanded=move || open.get().to_string() on:click=move |_| open.update(|open| *open = !*open)>
                "Create web funnel"<Icon name="updown" />
            </button>
            {move || open.get().then(|| view! {
                <div class="menu" role="menu" aria-label="Create web funnel" style="left: auto; right: 0; width: 220px">
                    <button type="button" role="menuitem" on:click=move |_| { open.set(false); on_start.run("starter".to_string()); }><Icon name="layers" /><span>"Start from the starter funnel"</span></button>
                    <button type="button" role="menuitem" on:click=move |_| { open.set(false); on_start.run("blank".to_string()); }><Icon name="plus" /><span>"Blank"</span></button>
                    {ai_available.then(|| view! {
                        <button type="button" role="menuitem" on:click=move |_| { open.set(false); on_start.run("ai".to_string()); }><Icon name="spark" /><span>"Build with AI"</span></button>
                    })}
                </div>
            })}
        </span>
    }
}

#[component]
fn LinksTable(
    project_id: String,
    rows: Vec<PurchaseLink>,
    on_edit: Callback<PurchaseLink>,
    reload: RwSignal<u32>,
) -> impl IntoView {
    let deleting = RwSignal::new(None::<PurchaseLink>);
    let project_for_toggle = project_id.clone();
    let project_for_delete = project_id.clone();
    view! {
        <>
            <div class="panel tbl">
                <table aria-label="Purchase links">
                    <thead><tr><th>"Name"</th><th>"Offering"</th><th>"URL"</th><th>"Expires"</th><th>"Status"</th><th class="amt">"Checkouts / purchases"</th><th aria-label="Actions"></th></tr></thead>
                    <tbody>
                        {rows.into_iter().map(|link| {
                            let name = link.name.clone();
                            let url = link.url.clone();
                            let url_for_user = url.clone();
                            let url_for_open = url.clone();
                            let toggle_link = link.clone();
                            let edit_link = link.clone();
                            let delete_link = link.clone();
                            let project = project_for_toggle.clone();
                            let items = vec![
                                MenuItem::action("Copy link", "copy", Callback::new(move |_| { let _ = copy_text(&url); })),
                                MenuItem::action("Copy link for a signed-in user", "userplus", Callback::new(move |_| { let _ = copy_text(&format!("{url_for_user}?app_user_id={{app_user_id}}")); })),
                                MenuItem::action("Open link", "arrow", Callback::new(move |_| { if let Some(window) = web_sys::window() { let _ = window.open_with_url_and_target(&url_for_open, "_blank"); } })),
                                MenuItem::action("Edit", "edit", Callback::new(move |_| on_edit.run(edit_link.clone()))),
                                MenuItem::action(if toggle_link.status == "disabled" { "Enable" } else { "Disable" }, if toggle_link.status == "disabled" { "play" } else { "archive" }, Callback::new(move |_| {
                                    let link = toggle_link.clone();
                                    let project = project.clone();
                                    spawn_local(async move {
                                        let _ = api::patch::<serde_json::Value, _>(&format!(
                                            "/v2/projects/{}/purchase_links/{}",
                                            project,
                                            crate::fmt::encode_uri_component(&link.id)
                                        ), &serde_json::json!({ "enabled": link.status == "disabled" })).await;
                                        reload.update(|value| *value += 1);
                                    });
                                })),
                                MenuItem::separator(),
                                MenuItem::action("Delete", "trash", Callback::new(move |_| deleting.set(Some(delete_link.clone())))),
                            ];
                            let status_tone = if link.status == "active" { "up" } else if link.status == "expired" { "down" } else { "muted" };
                            view! {
                                <tr>
                                    <td><b>{name.clone()}</b><span class="cellsub mono">{format!("/{}", link.slug)}</span></td>
                                    <td>{link.offering_display_name.clone().unwrap_or_else(|| "Deleted offering".to_string())}{link.offering_lookup_key.clone().map(|key| view! { <span class="cellsub mono">{key}</span> })}</td>
                                    <td class="url"><span class="hrow"><a class="wb-url ul" href=link.url.clone() target="_blank" rel="noreferrer" title=link.url.clone()>{link.url.clone()}</a><CopyButton value=link.url.clone() label=format!("Copy {name} link") /></span><span class="cellsub">"Add "<code>"?app_user_id="</code>" to buy for a signed-in user"</span></td>
                                    <td class="subtle">{link.expires_at.map(fmt::date).unwrap_or_else(|| "Never".to_string())}</td>
                                    <td><Tag tone=status_tone>{link.status.clone()}</Tag></td>
                                    <td class="amt">{link.checkouts}" / "{link.purchases}</td>
                                    <td class="amt"><Menu label=format!("Actions for {name}") items=items /></td>
                                </tr>
                            }
                        }).collect_view()}
                    </tbody>
                </table>
            </div>
            {move || deleting.get().map(|link| {
                let name = link.name.clone();
                let id = link.id.clone();
                let project = project_for_delete.clone();
                view! {
                    <ConfirmDialog
                        title=format!("Delete {name}?")
                        confirm_label="Delete link".to_string()
                        danger=true
                        on_confirm=Callback::new(move |_| {
                            let project = project.clone();
                            let id = id.clone();
                            spawn_local(async move {
                                let _ = api::delete::<serde_json::Value>(&format!(
                                    "/v2/projects/{}/purchase_links/{}",
                                    project,
                                    crate::fmt::encode_uri_component(&id)
                                )).await;
                                reload.update(|value| *value += 1);
                            });
                            deleting.set(None);
                        })
                        on_close=Callback::new(move |_| deleting.set(None))
                    >
                        <p>"The link stops working at once. Purchases made with it stay with their customers."</p>
                    </ConfirmDialog>
                }
            })}
        </>
    }
}

fn copy_text(value: &str) -> Result<(), wasm_bindgen::JsValue> {
    if let Some(window) = web_sys::window() {
        let _ = window.navigator().clipboard().write_text(value);
    }
    Ok(())
}

#[component]
fn LinkDialog(
    project_id: String,
    link: Option<PurchaseLink>,
    on_saved: Callback<()>,
    on_close: Callback<()>,
) -> impl IntoView {
    let editing = link.clone();
    let is_edit = link.is_some();
    let name = RwSignal::new(
        link.as_ref()
            .map(|link| link.name.clone())
            .unwrap_or_default(),
    );
    let offering = RwSignal::new(
        link.as_ref()
            .map(|link| link.offering_id.clone())
            .unwrap_or_default(),
    );
    let slug = RwSignal::new(
        link.as_ref()
            .map(|link| link.slug.clone())
            .unwrap_or_default(),
    );
    let discount = RwSignal::new(
        link.as_ref()
            .and_then(|link| link.discount_id.clone())
            .unwrap_or_default(),
    );
    let expires = RwSignal::new(date_input(link.as_ref().and_then(|link| link.expires_at)));
    let enabled = RwSignal::new(
        link.as_ref()
            .map(|link| link.status != "disabled")
            .unwrap_or(true),
    );
    let offerings = RwSignal::new(Vec::<Offering>::new());
    let discounts = RwSignal::new(Vec::<WebDiscount>::new());
    let web = RwSignal::new(None::<WebOverview>);
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);

    let project_for_load = project_id.clone();
    Effect::new(move |_| {
        let project = project_for_load.clone();
        spawn_local(async move {
            if let Ok(items) = catalog::list_all::<Offering>(&format!(
                "/v2/projects/{project}/offerings?expand=items.package.product"
            ))
            .await
            {
                offerings.set(items);
            }
        });
        let project = project_for_load.clone();
        spawn_local(async move {
            if let Ok(items) = web_lib::discounts(&project).await {
                discounts.set(items);
            }
        });
        let project = project_for_load.clone();
        spawn_local(async move {
            if let Ok(answer) = web_lib::overview(&project).await {
                web.set(Some(answer));
            }
        });
    });

    Effect::new(move |_| {
        if offering.get().is_empty() {
            let with_web = web
                .get()
                .map(|web| web.offerings_with_web_products)
                .unwrap_or_default();
            let all = offerings.get();
            if let Some(first) = all
                .iter()
                .find(|item| with_web.contains(&item.id))
                .or_else(|| all.first())
            {
                offering.set(first.id.clone());
            }
        }
    });
    let project_for_save = project_id.clone();
    let save = Callback::new(move |_| {
        let name_value = name.get_untracked().trim().to_string();
        if name_value.is_empty() {
            error.set(Some(
                "Give the link a name, for example Spring sale.".to_string(),
            ));
            return;
        }
        let with_web = web
            .get_untracked()
            .map(|web| web.offerings_with_web_products)
            .unwrap_or_default();
        let offering_value = {
            let chosen = offering.get_untracked();
            if chosen.is_empty() {
                let all = offerings.get_untracked();
                all.iter()
                    .find(|item| with_web.contains(&item.id))
                    .or_else(|| all.first())
                    .map(|item| item.id.clone())
                    .unwrap_or_default()
            } else {
                chosen
            }
        };
        if offering_value.is_empty() {
            error.set(Some("Create an offering first.".to_string()));
            return;
        }
        busy.set(true);
        error.set(None);
        let project = project_for_save.clone();
        let is_edit = editing.is_some();
        let editing = editing.clone();
        let on_saved = on_saved;
        let on_close = on_close;
        let slug_value = slug.get_untracked().trim().to_lowercase();
        let discount_value = discount.get_untracked();
        let mut body = serde_json::json!({
            "name": name_value,
            "offering_id": offering_value,
            "discount_id": (!discount_value.is_empty()).then_some(discount_value),
            "expires_at": end_of_day(&expires.get_untracked()),
        });
        if !slug_value.is_empty() {
            body["slug"] = serde_json::json!(slug_value);
        }
        if is_edit {
            body["enabled"] = serde_json::json!(enabled.get_untracked());
        }
        spawn_local(async move {
            let result = if let Some(link) = editing {
                api::patch::<serde_json::Value, _>(
                    &format!(
                        "/v2/projects/{}/purchase_links/{}",
                        project,
                        crate::fmt::encode_uri_component(&link.id)
                    ),
                    &body,
                )
                .await
            } else {
                api::post::<serde_json::Value, _>(
                    &format!("/v2/projects/{project}/purchase_links"),
                    &body,
                )
                .await
            };
            match result {
                Ok(_) => {
                    on_saved.run(());
                    on_close.run(());
                }
                Err(failure) => {
                    error.set(Some(api_error(&failure).0));
                    busy.set(false);
                }
            }
        });
    });

    let footer = view! {
        <button type="button" class="btn btn-line" on:click=move |_| on_close.run(())>"Cancel"</button>
        <button type="button" class="btn btn-dark" disabled=move || busy.get() on:click=move |_| save.run(())>{move || if busy.get() { "Saving…" } else if is_edit { "Save link" } else { "Create link" }}</button>
    }.into_any();
    view! {
        <Dialog title=if link.is_some() { "Edit purchase link" } else { "Create purchase link" } footer=footer on_close=on_close>
            <form class="stack" on:submit=move |event| { event.prevent_default(); save.run(()); } novalidate=true>
                <div class="field"><label for="pl-name">"Name"</label><input id="pl-name" class="input" maxlength="120" placeholder="Spring sale" prop:value=move || name.get() on:input=move |event| name.set(event_target_value(&event)) /><span class="hint">"Only you see it. The page shows the offering's name."</span></div>
                <div class="field"><label for="pl-offering">"Offering"</label><select id="pl-offering" class="select" prop:value=move || offering.get() on:change=move |event| offering.set(event_target_value(&event))>{move || offerings.get().into_iter().map(|item| view! { <option value=item.id.clone()>{format!("{} ({})", item.display_name, item.lookup_key)}</option> }).collect_view()}</select><span class="hint">"The page shows this offering's packages with their web prices."</span></div>
                <div class="field"><label for="pl-slug">"Address"</label><input id="pl-slug" class="input mono" placeholder="made from the name" prop:value=move || slug.get() on:input=move |event| slug.set(event_target_value(&event)) /><span class="hint">{move || format!("Optional. The end of the link: {}/{}", web.get().map(|web| web.project_base).unwrap_or_default(), if slug.get().trim().is_empty() { "spring-sale".to_string() } else { slug.get().trim().to_string() })}</span></div>
                <div class="field"><label for="pl-discount">"Automatic discount"</label><select id="pl-discount" class="select" prop:value=move || discount.get() on:change=move |event| discount.set(event_target_value(&event))><option value="">"None"</option>{move || discounts.get().into_iter().map(|discount| view! { <option value=discount.id.clone()>{format!("{} · {}", discount.customer_facing_name, discount.label)}</option> }).collect_view()}</select><span class="hint">"Optional. Applied without a code. Buyers can still enter a code instead."</span></div>
                <div class="field"><label for="pl-expires">"Expires"</label><input id="pl-expires" class="input" type="date" prop:value=move || expires.get() on:input=move |event| expires.set(event_target_value(&event)) /><span class="hint">"Optional. After this day the link shows an expired page."</span></div>
                {link.is_some().then(|| view! {
                    <label class="check"><input type="checkbox" prop:checked=move || enabled.get() on:change=move |event| enabled.set(event_target_checked(&event)) /><span><b>"Enabled"</b><small>"A disabled link shows an expired page."</small></span></label>
                })}
                {move || error.get().map(|message| view! { <div class="banner err" role="alert">{message}</div> })}
            </form>
        </Dialog>
    }
}

#[component]
fn NewFunnelDialog(
    project_id: String,
    start: String,
    on_saved: Callback<()>,
    on_close: Callback<()>,
) -> impl IntoView {
    let ai = RwSignal::new(None::<FunnelAi>);
    let name = RwSignal::new(match start.as_str() {
        "blank" => "New funnel".to_string(),
        "ai" => "AI funnel".to_string(),
        _ => "Onboarding funnel".to_string(),
    });
    let prompt = RwSignal::new(String::new());
    let busy = RwSignal::new(None::<String>);
    let error = RwSignal::new(None::<String>);
    let navigate = use_navigate();
    let project_for_ai = project_id.clone();
    Effect::new(move |_| {
        let project = project_for_ai.clone();
        spawn_local(async move {
            if let Ok(answer) = web_lib::funnel_ai(&project).await {
                ai.set(Some(answer));
            }
        });
    });
    let project_for_save = project_id.clone();
    let start_for_save = start.clone();
    let save = Callback::new(move |_| {
        let name_value = name.get_untracked().trim().to_string();
        if name_value.is_empty() {
            error.set(Some("Give the funnel a name.".to_string()));
            return;
        }
        if start_for_save == "ai" && prompt.get_untracked().trim().len() < 3 {
            error.set(Some("Describe the funnel in a few words.".to_string()));
            return;
        }
        busy.set(Some(if start_for_save == "ai" {
            "gen".to_string()
        } else {
            "save".to_string()
        }));
        error.set(None);
        let project = project_for_save.clone();
        let start_value = start_for_save.clone();
        let prompt_value = prompt.get_untracked().trim().to_string();
        let navigate = navigate.clone();
        let on_saved = on_saved;
        let on_close = on_close;
        spawn_local(async move {
            let mut draft = None;
            if start_value == "ai" {
                match api::post::<serde_json::Value, _>(
                    &format!("/v2/projects/{project}/funnels/generate"),
                    &serde_json::json!({ "prompt": prompt_value }),
                )
                .await
                {
                    Ok(answer) => draft = answer.get("draft").cloned(),
                    Err(failure) => {
                        error.set(Some(api_error(&failure).0));
                        busy.set(None);
                        return;
                    }
                }
            }
            busy.set(Some("save".to_string()));
            let body = if let Some(draft) = draft {
                serde_json::json!({ "name": name_value, "draft": draft })
            } else {
                serde_json::json!({ "name": name_value, "template": if start_value == "blank" { "blank" } else { "starter" } })
            };
            match api::post::<web_lib::Funnel, _>(&format!("/v2/projects/{project}/funnels"), &body)
                .await
            {
                Ok(funnel) => {
                    on_saved.run(());
                    on_close.run(());
                    navigate(
                        &format!(
                            "/projects/{project}/funnels/{}",
                            crate::fmt::encode_uri_component(&funnel.id)
                        ),
                        NavigateOptions::default(),
                    );
                }
                Err(failure) => {
                    error.set(Some(api_error(&failure).0));
                    busy.set(None);
                }
            }
        });
    });
    let is_ai = start == "ai";
    let footer = view! {
        <button type="button" class="btn btn-line" on:click=move |_| on_close.run(())>"Cancel"</button>
        <button type="button" class="btn btn-dark" disabled=move || busy.get().is_some() on:click=move |_| save.run(())>
            {is_ai.then(|| view! { <Icon name="spark" /> })}
            {move || match busy.get().as_deref() {
                Some("gen") => "Generating…".to_string(),
                Some("save") => "Creating…".to_string(),
                _ if is_ai => "Generate funnel".to_string(),
                _ => "Create funnel".to_string(),
            }}
        </button>
    }.into_any();
    let title = if start == "ai" {
        "Build a funnel with AI"
    } else if start == "blank" {
        "New blank funnel"
    } else {
        "New funnel from the starter"
    };
    let start_for_body = start.clone();
    view! {
        <Dialog title=title.to_string() footer=footer on_close=on_close>
            <form class="stack" on:submit=move |event| { event.prevent_default(); save.run(()); } novalidate=true>
                <div class="field"><label for="nf-name">"Name"</label><input id="nf-name" class="input" maxlength="120" prop:value=move || name.get() on:input=move |event| name.set(event_target_value(&event)) /><span class="hint">"Also the end of the public address (you can change it later)."</span></div>
                {(start_for_body == "starter").then(|| view! { <p class="section-sub">"Five steps to edit: a question, an info page, an email step, the paywall with your current offering, and the success page."</p> })}
                {(start_for_body == "blank").then(|| view! { <p class="section-sub">"The paywall and the success page. Add questions and info steps in the builder."</p> })}
                {(start_for_body == "ai").then(|| view! {
                    <>
                        <div class="field"><label for="nf-prompt">"Describe the funnel"</label><textarea id="nf-prompt" class="textarea wb-prompt" rows="4" maxlength=ai.get().map(|ai| ai.max_prompt_length).unwrap_or(1000).to_string() placeholder="A sleep app: ask about sleep goals and bedtime, then offer a 7-day free trial." prop:value=move || prompt.get() on:input=move |event| prompt.set(event_target_value(&event)) /><span class="hint">"Who it is for, the questions to ask, and the offer."</span></div>
                        <div class="pw-ai-ex">{["A sleep app","A language app quiz","A fitness app for beginners"].into_iter().map(|example| view! { <button type="button" class="chip" on:click=move |_| prompt.set(match example { "A sleep app" => "A sleep app: ask about sleep goals and bedtime, then offer a 7-day free trial.", "A language app quiz" => "A language app quiz: which language, current level, daily time. Yearly plan first.", _ => "A fitness app for beginners with an email step before the paywall." }.to_string())>{example}</button> }).collect_view()}</div>
                    </>
                })}
                {move || error.get().map(|message| view! { <div class="banner err" role="alert">{message}</div> })}
            </form>
        </Dialog>
    }
}
