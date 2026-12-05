//! Integrations catalogue (/projects/:id/integrations), ported from
//! `apps/dashboard/src/pages/setup/Integrations.tsx`.

use leptos::prelude::*;
use leptos_router::hooks::use_params_map;
use wasm_bindgen_futures::spawn_local;

use crate::api;
use crate::components::icons::Icon;
use crate::components::ui::{PageHead, Tag};
use crate::pages::integrations_lib::{self, IntegrationCatalog, BUILT_IN, CATS};
use crate::pages::shell::Shell;

#[derive(Clone, Debug, Default, serde::Deserialize)]
struct ExportRow {
    #[allow(dead_code)]
    #[serde(default)]
    id: String,
}

#[derive(Clone, Debug)]
struct Card {
    id: String,
    name: String,
    category: String,
    text: String,
    to: String,
    via: bool,
}

#[component]
pub fn IntegrationsPage() -> impl IntoView {
    let params = use_params_map();
    let project = move || params.read().get("id").unwrap_or_default();
    view! { <Integrations project_id=Signal::derive(project) /> }
}

#[component]
fn Integrations(project_id: Signal<String>) -> impl IntoView {
    let catalog = RwSignal::new(Vec::<Card>::new());
    let partners = RwSignal::new(Vec::<crate::pages::integrations_lib::Integration>::new());
    let webhooks = RwSignal::new(0_usize);
    let exports = RwSignal::new(0_usize);
    let category = RwSignal::new("all".to_string());
    let query = RwSignal::new(String::new());
    Effect::new(move |_| {
        let project = project_id.get();
        if project.is_empty() {
            return;
        }
        let project_catalog = project.clone();
        spawn_local(async move {
            let mut cards = BUILT_IN
                .iter()
                .map(|(id, name, category, text)| Card {
                    id: id.to_string(),
                    name: name.to_string(),
                    category: category.to_string(),
                    text: text.to_string(),
                    to: id.to_string(),
                    via: false,
                })
                .collect::<Vec<_>>();
            if let Ok(answer) = api::get::<IntegrationCatalog>(&format!(
                "/v2/projects/{project_catalog}/integrations/catalog"
            ))
            .await
            {
                let known = CATS.iter().map(|(id, _, _)| *id).collect::<Vec<_>>();
                for spec in answer.items {
                    cards.push(Card {
                        id: spec.kind.clone(),
                        name: spec.name,
                        category: if known.contains(&spec.category.as_str()) {
                            spec.category
                        } else {
                            "core".to_string()
                        },
                        text: spec.description,
                        to: spec.kind,
                        via: spec.api.as_deref() == Some("webhook"),
                    });
                }
            }
            cards.sort_by(|a, b| {
                let pa = integrations_lib::catalog_position(&a.id);
                let pb = integrations_lib::catalog_position(&b.id);
                match (pa, pb) {
                    (Some(pa), Some(pb)) => pa.cmp(&pb),
                    (Some(_), None) => std::cmp::Ordering::Less,
                    (None, Some(_)) => std::cmp::Ordering::Greater,
                    (None, None) => a
                        .category
                        .cmp(&b.category)
                        .then_with(|| a.name.cmp(&b.name)),
                }
            });
            catalog.set(cards);
        });
        let project_partners = project.clone();
        spawn_local(async move {
            if let Ok(items) = crate::pages::catalog::list_all::<integrations_lib::Integration>(
                &format!("/v2/projects/{project_partners}/integrations/partners"),
            )
            .await
            {
                partners.set(items);
            }
        });
        let project_hooks = project.clone();
        spawn_local(async move {
            if let Ok(items) =
                crate::pages::catalog::list_all::<crate::pages::webhooks_lib::Webhook>(&format!(
                    "/v2/projects/{project_hooks}/integrations/webhooks"
                ))
                .await
            {
                webhooks.set(items.len());
            }
        });
        let project_exports = project;
        spawn_local(async move {
            if let Ok(items) = crate::pages::catalog::list_all::<ExportRow>(&format!(
                "/v2/projects/{project_exports}/integrations/exports"
            ))
            .await
            {
                exports.set(items.len());
            }
        });
    });
    let active_count = move |card: &Card| -> usize {
        match card.id.as_str() {
            "webhooks" => webhooks.get(),
            "exports" => exports.get(),
            _ => partners
                .get()
                .iter()
                .filter(|integration| integration.kind == card.id)
                .count(),
        }
    };
    let count = move |category_id: &str| -> usize {
        let cards = catalog.get();
        match category_id {
            "all" => cards.len(),
            "active" => cards.iter().filter(|card| active_count(card) > 0).count(),
            _ => cards
                .iter()
                .filter(|card| card.category == category_id)
                .count(),
        }
    };
    let project_for_shell = project_id.get_untracked();
    let project_for_cards = project_id;
    view! {
        <Shell title="Integrations" project_id=project_for_shell>
            <div class="page">
                <PageHead title="Integrations" sub="Send purchase events to the tools you already use, and your data to your own bucket. Event names match RevenueCat's, so dashboards built on them keep working." />
                <div class="integ">
                    <nav class="rail" aria-label="Integration categories">
                        <button type="button" aria-pressed=move || (category.get() == "all").to_string() on:click=move |_| category.set("all".to_string())>"All categories"<span class="num mono">{move || count("all")}</span></button>
                        <button type="button" aria-pressed=move || (category.get() == "active").to_string() on:click=move |_| category.set("active".to_string())>"Active"<span class="num mono">{move || count("active")}</span></button>
                        {CATS.iter().map(|(id, label, _)| {
                            let id_value = id.to_string();
                            let id_for_click = id_value.clone();
                            view! {
                                <button type="button" aria-pressed=move || (category.get() == id_value).to_string() on:click=move |_| category.set(id_for_click.clone())>{*label}<span class="num mono">{move || count(id)}</span></button>
                            }
                        }).collect_view()}
                    </nav>
                    <div class="stack">
                        <div class="isearch">
                            <Icon name="search" />
                            <input aria-label="Search integrations" placeholder="Search integrations" prop:value=move || query.get() on:input=move |event| query.set(event_target_value(&event)) />
                        </div>
                        {move || {
                            let current = category.get();
                            let search = query.get().trim().to_lowercase();
                            let cards = catalog.get();
                            let shown = cards.into_iter().filter(|card| {
                                (current == "all" || (current == "active" && active_count(card) > 0) || card.category == current)
                                    && (search.is_empty() || format!("{} {}", card.name, card.text).to_lowercase().contains(&search))
                            }).collect::<Vec<_>>();
                            if shown.is_empty() {
                                return view! {
                                    <div class="empty">
                                        <h3>{if current == "active" { "No active integrations yet" } else { "No integration matches" }}</h3>
                                        <p>{if current == "active" { "Add a webhook, connect a tool, or set up a data export." } else { "Try another name." }}</p>
                                        {(current == "active").then(|| view! { <a class="btn btn-dark" href=format!("/projects/{}/integrations/webhooks/new", project_for_cards.get())>"Add a webhook"</a> })}
                                    </div>
                                }.into_any();
                            }
                            if current == "all" {
                                view! {
                                    <>
                                        {CATS.iter().filter(|(id, _, _)| shown.iter().any(|card| card.category == *id)).map(|(id, label, text)| {
                                            let cards = shown.iter().filter(|card| card.category == *id).cloned().collect::<Vec<_>>();
                                            view! {
                                                <section class="stack tight" aria-labelledby=format!("cat-{id}")>
                                                    <div class="group-h"><h2 id=format!("cat-{id}")>{*label}</h2><p>{*text}</p></div>
                                                    <div class="cards">{cards.into_iter().map(|card| { let count = active_count(&card); integration_card(card, project_for_cards.get_untracked(), count) }).collect_view()}</div>
                                                </section>
                                            }
                                        }).collect_view()}
                                    </>
                                }.into_any()
                            } else {
                                view! {
                                    <div class="cards">{shown.into_iter().map(|card| { let count = active_count(&card); integration_card(card, project_for_cards.get_untracked(), count) }).collect_view()}</div>
                                }.into_any()
                            }
                        }}
                    </div>
                </div>
            </div>
        </Shell>
    }
}

fn integration_card(card: Card, project: String, active_count: usize) -> impl IntoView {
    let initials = card.name.chars().take(2).collect::<String>();
    view! {
        <a class="card" href=format!("/projects/{project}/integrations/{}", card.to) data-integration=card.id.clone()>
            <div class="card-h">
                <span class="mono-tile" aria-hidden=true>{initials}</span><b>{card.name.clone()}</b>
                {if active_count > 0 {
                    view! { <Tag tone="up">"Active · "{active_count}</Tag> }.into_any()
                } else {
                    view! { <Tag tone="muted">"Set up"</Tag> }.into_any()
                }}
            </div>
            <p>{card.text}</p>
            {card.via.then(|| view! { <span class="cellsub">"Via webhook"</span> })}
        </a>
    }
}
