//! The template gallery, ported from `apps/dashboard/src/pages/paywalls/Gallery.tsx`:
//! `/projects/:projectId/paywalls/templates`. Filters on the left, the ten templates from
//! `packages/core/src/paywalls/gallery.ts`, and a live-looking phone preview per card.
//!
//! The previews are the React renderer's own markup, captured once for the seeded project's
//! Standard plans offering (`paywall_previews.rs`): the same `<figure class="pwr-phone">` and inline
//! styles, so the pixels match without porting the 600-line components renderer. Changing the
//! preview offering, its packages or the project's prices does not redraw them yet; see the README.

use leptos::prelude::*;
use leptos_router::hooks::{use_navigate, use_params_map};
use leptos_router::NavigateOptions;
use wasm_bindgen_futures::spawn_local;

use crate::api;
use crate::components::ui::{Dialog, Field, Tag};
use crate::fmt::encode_uri_component;
use crate::pages::catalog::v2;
use crate::pages::paywall_lib::{
    self, any_real_price, free_offerings, CatalogProduct, Offering, Paywall,
};
use crate::pages::paywall_previews::{preview_html, sample_preview_html};
use crate::pages::shell::Shell;
use crate::session::Session;

#[derive(Clone, Copy)]
struct TemplateDef {
    id: &'static str,
    name: &'static str,
    description: &'static str,
    screens: i64,
    purchase_method: &'static str,
    packages: i64,
    tiers: i64,
    evidence: &'static str,
}

/// `PAYWALL_TEMPLATES` in `packages/core/src/paywalls/gallery.ts`, in its order.
const TEMPLATES: &[TemplateDef] = &[
    TemplateDef { id: "trial_timeline", name: "Trial timeline", description: "Explains the free trial day by day, then two plans with yearly selected.", screens: 1, purchase_method: "in_app", packages: 2, tiers: 1, evidence: "A “how your free trial works” timeline: +23% trial starts and 55% fewer complaints (Blinkist)." },
    TemplateDef { id: "annual_two_plan", name: "Annual first", description: "Benefits, then yearly and monthly with yearly selected and a savings badge.", screens: 1, purchase_method: "in_app", packages: 2, tiers: 1, evidence: "Yearly pre-selected moved the yearly share of purchases from 37% to 63% (Superwall)." },
    TemplateDef { id: "feature_hero", name: "Feature hero", description: "A full-width image on top, five benefits with icons, plans side by side.", screens: 1, purchase_method: "in_app", packages: 2, tiers: 1, evidence: "Opening on value with 3–5 benefit lines and icons is the 2026 default for top-grossing apps." },
    TemplateDef { id: "comparison", name: "Free vs Pro", description: "A short comparison of the free plan and Pro, then two plans.", screens: 1, purchase_method: "in_app", packages: 2, tiers: 1, evidence: "Keep the table short: a simple paywall beat a long feature-comparison chart by 111% (Superwall)." },
    TemplateDef { id: "minimal", name: "Minimal", description: "A headline, your plans and one button.", screens: 1, purchase_method: "in_app", packages: 3, tiers: 1, evidence: "Native-looking, simple paywalls beat heavily designed ones; plain plan names add 10% (Superwall)." },
    TemplateDef { id: "onboarding_pages", name: "Story pages", description: "Three swipeable pages of value before the plans, like the last steps of onboarding.", screens: 3, purchase_method: "in_app", packages: 2, tiers: 1, evidence: "Paywalls of 2–3 pages converted 12.41% against 9.07% for one page, +37% over 40M views (Superwall 2026)." },
    TemplateDef { id: "countdown_offer", name: "Limited offer", description: "A countdown to the end of an offer, one plan, a strong button. Dark.", screens: 1, purchase_method: "in_app", packages: 1, tiers: 1, evidence: "A discounted offer after a cancelled purchase made 17% of total revenue, with half the refunds (Superwall)." },
    TemplateDef { id: "tiers_tabs", name: "Tiers", description: "Two tiers in tabs (Plus and Pro), each with its own benefits and two plans.", screens: 1, purchase_method: "in_app", packages: 4, tiers: 2, evidence: "Tiers let a customer pick a level first and a period second; tabs keep both on one screen." },
    TemplateDef { id: "social_proof", name: "Reviews", description: "Rating, a user count and one real review, then two plans.", screens: 1, purchase_method: "in_app", packages: 2, tiers: 1, evidence: "Real reviews with price anchoring: +17% revenue per user; with one strong statistic, +72% install-to-trial (RevenueCat)." },
    TemplateDef { id: "web_checkout", name: "Web checkout", description: "Benefits and plans; the button opens web checkout instead of the store sheet.", screens: 1, purchase_method: "web", packages: 2, tiers: 1, evidence: "Web checkout keeps the store fee; use it only where the store rules allow external purchases." },
];

const PACKAGES: &[(&str, &str)] = &[("any", "Any"), ("1", "1"), ("2", "2"), ("3", "3 or more")];
const TIERS: &[(&str, &str)] = &[("any", "Any"), ("1", "1"), ("2", "2 or more")];

#[component]
pub fn PaywallGalleryPage() -> impl IntoView {
    let params = use_params_map();
    view! {
        {move || {
            let project = params.read().get("id").unwrap_or_default();
            view! { <GalleryRoute project_id=project /> }
        }}
    }
}

#[component]
fn GalleryRoute(project_id: String) -> impl IntoView {
    let session = expect_context::<Session>();
    let navigate = use_navigate();
    let query = leptos_router::hooks::use_query_map();
    let initial = |key: &str, default: &str| {
        query
            .with_untracked(|query| query.get(key))
            .unwrap_or_else(|| default.to_string())
    };
    let screens = RwSignal::new(initial("screens", "single,multiple"));
    let method = RwSignal::new(initial("method", "in_app,web"));
    let packages = RwSignal::new(initial("packages", "any"));
    let tiers = RwSignal::new(initial("tiers", "any"));
    let offering = RwSignal::new(initial("offering", ""));
    let picking = RwSignal::new(None::<&'static str>);

    let offerings = RwSignal::new(Vec::<Offering>::new());
    let paywalls = RwSignal::new(Vec::<Paywall>::new());
    let products = RwSignal::new(Vec::<CatalogProduct>::new());

    let base = format!("/projects/{project_id}/paywalls/templates");
    let navigate_for_sync = navigate.clone();
    let base_for_sync = base.clone();
    let sync = Callback::new(move |()| {
        let mut pairs: Vec<(&str, String)> = Vec::new();
        let screens_value = screens.get_untracked();
        if screens_value != "single,multiple" {
            pairs.push(("screens", screens_value));
        }
        let method_value = method.get_untracked();
        if method_value != "in_app,web" {
            pairs.push(("method", method_value));
        }
        let packages_value = packages.get_untracked();
        if packages_value != "any" {
            pairs.push(("packages", packages_value));
        }
        let tiers_value = tiers.get_untracked();
        if tiers_value != "any" {
            pairs.push(("tiers", tiers_value));
        }
        let offering_value = offering.get_untracked();
        if !offering_value.is_empty() {
            pairs.push(("offering", offering_value));
        }
        let mut url = base_for_sync.clone();
        if !pairs.is_empty() {
            url.push('?');
            url.push_str(
                &pairs
                    .iter()
                    .map(|(key, value)| format!("{key}={}", encode_uri_component(value)))
                    .collect::<Vec<_>>()
                    .join("&"),
            );
        }
        navigate_for_sync(
            &url,
            NavigateOptions {
                replace: true,
                ..Default::default()
            },
        );
    });

    let project_for_offerings = project_id.clone();
    Effect::new(move |_| {
        let path = project_for_offerings.clone();
        spawn_local(async move {
            if let Ok(items) = paywall_lib::active_offerings(&path).await {
                offerings.set(items);
            }
        });
    });
    let project_for_paywalls = project_id.clone();
    Effect::new(move |_| {
        let path = project_for_paywalls.clone();
        spawn_local(async move {
            if let Ok(items) = paywall_lib::paywalls(&path).await {
                paywalls.set(items);
            }
        });
    });
    let project_for_products = project_id.clone();
    Effect::new(move |_| {
        let path = project_for_products.clone();
        spawn_local(async move {
            if let Ok(items) = paywall_lib::products(&path).await {
                products.set(items);
            }
        });
    });

    let free = move || free_offerings(&offerings.get(), &paywalls.get());
    let preview_off = move || -> Option<Offering> {
        let all = offerings.get();
        let chosen = offering.get();
        let available = free();
        all.iter()
            .find(|candidate| candidate.id == chosen)
            .or_else(|| available.iter().find(|candidate| candidate.is_current))
            .or_else(|| available.first())
            .or_else(|| all.first())
            .cloned()
    };
    let any_real = move || {
        preview_off()
            .map(|offering| any_real_price(&offering, &products.get()))
            .unwrap_or(false)
    };

    let toggle = Callback::new(move |(target, value): (&'static str, &'static str)| {
        let signal = if target == "screens" { screens } else { method };
        let mut list = signal
            .get_untracked()
            .split(',')
            .filter(|entry| !entry.is_empty())
            .map(str::to_string)
            .collect::<Vec<_>>();
        if list.iter().any(|entry| entry == value) {
            list.retain(|entry| entry != value);
        } else {
            list.push(value.to_string());
        }
        signal.set(list.join(","));
        sync.run(());
    });

    let project_for_clear = project_id.clone();
    let navigate_for_clear = navigate.clone();
    let clear = Callback::new(move |()| {
        screens.set("single,multiple".to_string());
        method.set("in_app,web".to_string());
        packages.set("any".to_string());
        tiers.set("any".to_string());
        offering.set(String::new());
        navigate_for_clear(
            &format!("/projects/{project_for_clear}/paywalls/templates"),
            NavigateOptions {
                replace: true,
                ..Default::default()
            },
        );
    });

    let project_for_shell = project_id.clone();
    let project_for_crumb = project_id.clone();
    let project_for_cards = StoredValue::new(project_id.clone());
    let project_for_dialog = project_id.clone();
    let project_for_dialog_name = StoredValue::new(project_id.clone());
    let crumbs = view! {
        <>
            <a class="cat-crumb-up" href=format!("/projects/{project_for_crumb}/paywalls")>"Paywalls"</a>
            <span class="cat-crumb-up">"/"</span>
            <b class="cat-crumb">"Select template"</b>
        </>
    }
    .into_any();

    view! {
        <Shell title="Templates" project_id=project_for_shell crumbs=crumbs>
            <div class="pw-gallery">
                <aside class="pw-filters" aria-label="Filters">
                    <fieldset>
                        <legend class="label">"Number of screens"</legend>
                        <label class="check">
                            <input type="checkbox" prop:checked=move || screens.get().split(',').any(|value| value == "single") on:change=move |_| toggle.run(("screens", "single")) />
                            "Single screen"
                        </label>
                        <label class="check">
                            <input type="checkbox" prop:checked=move || screens.get().split(',').any(|value| value == "multiple") on:change=move |_| toggle.run(("screens", "multiple")) />
                            "Multiple screens"
                        </label>
                    </fieldset>
                    <fieldset>
                        <legend class="label">"Purchase method"</legend>
                        <label class="check">
                            <input type="checkbox" prop:checked=move || method.get().split(',').any(|value| value == "in_app") on:change=move |_| toggle.run(("method", "in_app")) />
                            "In-app purchase"
                        </label>
                        <label class="check">
                            <input type="checkbox" prop:checked=move || method.get().split(',').any(|value| value == "web") on:change=move |_| toggle.run(("method", "web")) />
                            "Web purchase"
                        </label>
                    </fieldset>
                    <Field label="Number of packages" html_for="f-pk">
                        <select id="f-pk" class="select" prop:value=move || packages.get() on:change=move |event| {
                            packages.set(event_target_value(&event));
                            sync.run(());
                        }>
                            {PACKAGES.iter().map(|(value, label)| view! { <option value=*value>{*label}</option> }).collect_view()}
                        </select>
                    </Field>
                    <Field label="Number of tiers" html_for="f-tiers">
                        <select id="f-tiers" class="select" prop:value=move || tiers.get() on:change=move |event| {
                            tiers.set(event_target_value(&event));
                            sync.run(());
                        }>
                            {TIERS.iter().map(|(value, label)| view! { <option value=*value>{*label}</option> }).collect_view()}
                        </select>
                    </Field>
                    {move || {
                        let all = offerings.get();
                        if all.is_empty() {
                            return ().into_any();
                        }
                        let current = preview_off().map(|offering| offering.id).unwrap_or_default();
                        view! {
                            <Field label="Preview with offering" html_for="f-off" hint="Previews use its packages.">
                                <select id="f-off" class="select" prop:value=current on:change=move |event| {
                                    offering.set(event_target_value(&event));
                                    sync.run(());
                                }>
                                    {all.iter().map(|offering| view! { <option value=offering.id.clone()>{offering.display_name.clone()}</option> }).collect_view()}
                                </select>
                            </Field>
                        }.into_any()
                    }}
                    <p class="subtle pw-count" aria-live="polite">
                        {move || {
                            let count = shown(&screens, &method, &packages, &tiers).len();
                            format!("{count} of {} templates", TEMPLATES.len())
                        }}
                    </p>
                </aside>
                <div class="pw-grid-wrap">
                    <div class="head">
                        <div>
                            <h1>"Select template"</h1>
                            <p>
                                {"Each layout comes from a measured 2026 result. "}
                                {move || if any_real() {
                                    "Prices are your products' Test Store prices, with sample values where a product has none"
                                } else {
                                    "Prices show as sample values here"
                                }}
                                {"; the app shows the store's local prices."}
                            </p>
                        </div>
                    </div>
                    {move || {
                        let visible = shown(&screens, &method, &packages, &tiers);
                        if visible.is_empty() {
                            return view! {
                                <div class="empty">
                                    <b>"No template matches these filters."</b>
                                    <button type="button" class="btn btn-line" on:click=move |_| clear.run(())>"Clear filters"</button>
                                </div>
                            }.into_any();
                        }
                        let project_name = session
                            .me
                            .get()
                            .and_then(|me| {
                                let id = project_for_cards.get_value();
                                me.projects
                                    .into_iter()
                                    .find(|project| project.id == id)
                                    .map(|project| project.name)
                            })
                            .unwrap_or_default();
                        let app_name = if project_name.trim().is_empty() {
                            "Premium".to_string()
                        } else {
                            project_name.trim().to_string()
                        };
                        let samples = preview_off()
                            .map(|offering| offering.packages.map(|page| page.items.is_empty()).unwrap_or(true))
                            .unwrap_or(true);
                        let cards = visible.into_iter().map(|template| {
                            let id = template.id;
                            let label = format!("Use template {}", template.name);
                            let preview = if samples {
                                sample_preview_html(id).unwrap_or_default()
                            } else {
                                preview_html(id).unwrap_or_default()
                            };
                            let html = format!(
                                "{}<span class=\"pw-card-cta\">Use template</span>",
                                preview.replace("__APP__", &app_name)
                            );
                            view! {
                                <li class="pw-card">
                                    <button type="button" class="pw-card-prev" aria-label=label on:click=move |_| picking.set(Some(id)) inner_html=html></button>
                                    <div class="pw-card-b">
                                        <div class="pw-card-t">
                                            <b>{template.name}</b>
                                            {(template.screens > 1).then(|| view! { <Tag>{format!("{} pages", template.screens)}</Tag> })}
                                            {(template.purchase_method == "web").then(|| view! { <Tag tone="info">"Web"</Tag> })}
                                            {(template.tiers > 1).then(|| view! { <Tag tone="gold">{format!("{} tiers", template.tiers)}</Tag> })}
                                        </div>
                                        <p>{template.description}</p>
                                        <p class="pw-card-ev" title=template.evidence>{template.evidence}</p>
                                    </div>
                                </li>
                            }
                        }).collect_view();
                        view! { <ul class="pw-cards" aria-label="Templates">{cards}</ul> }.into_any()
                    }}
                </div>
            </div>
            {move || picking.get().and_then(|id| TEMPLATES.iter().find(|template| template.id == id).copied()).map(|template| {
                let free_now = free();
                let preview = preview_off();
                view! {
                    <UseTemplateDialog
                        project_id=project_for_dialog.clone()
                        template=template
                        free=free_now
                        preview_off=preview
                        project_name=session.me.get().and_then(|me| {
                        let id = project_for_dialog_name.get_value();
                        me.projects.into_iter().find(|project| project.id == id).map(|project| project.name)
                    }).unwrap_or_default()
                        on_close=Callback::new(move |_| picking.set(None))
                    />
                }
            })}
        </Shell>
    }
}

#[component]
fn UseTemplateDialog(
    project_id: String,
    template: TemplateDef,
    free: Vec<Offering>,
    preview_off: Option<Offering>,
    project_name: String,
    on_close: Callback<()>,
) -> impl IntoView {
    let initial_offering = preview_off
        .clone()
        .filter(|offering| free.iter().any(|candidate| candidate.id == offering.id))
        .or_else(|| free.first().cloned());
    let offering = RwSignal::new(
        initial_offering
            .map(|offering| offering.id)
            .unwrap_or_default(),
    );
    let app_name = RwSignal::new(project_name);
    let accent = RwSignal::new(String::new());
    let terms = RwSignal::new(String::new());
    let privacy = RwSignal::new(String::new());
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let navigate = use_navigate();
    let free_for_field = free.clone();
    let project = project_id.clone();
    let name = template.name;
    let create = Callback::new(move |()| {
        if busy.get_untracked() {
            return;
        }
        busy.set(true);
        error.set(None);
        let project = project.clone();
        let navigate = navigate.clone();
        let offering_id = offering.get_untracked();
        let chosen = free
            .iter()
            .find(|candidate| candidate.id == offering_id)
            .cloned();
        let mut options = serde_json::Map::new();
        let app = app_name.get_untracked().trim().to_string();
        if !app.is_empty() {
            options.insert("app_name".to_string(), serde_json::json!(app));
        }
        let accent_value = accent.get_untracked();
        if !accent_value.is_empty() {
            options.insert("accent_color".to_string(), serde_json::json!(accent_value));
        }
        let terms_value = terms.get_untracked().trim().to_string();
        if !terms_value.is_empty() {
            options.insert("terms_url".to_string(), serde_json::json!(terms_value));
        }
        let privacy_value = privacy.get_untracked().trim().to_string();
        if !privacy_value.is_empty() {
            options.insert("privacy_url".to_string(), serde_json::json!(privacy_value));
        }
        spawn_local(async move {
            let mut body = serde_json::json!({
                "template_id": template.id,
                "name": match &chosen {
                    Some(candidate) => format!("{} · {}", name, candidate.display_name),
                    None => name.to_string(),
                },
            });
            if let Some(chosen) = &chosen {
                body["offering_id"] = serde_json::json!(chosen.id);
            }
            if !options.is_empty() {
                body["template_options"] = serde_json::Value::Object(options);
            }
            match api::post::<Paywall, _>(&format!("{}/paywalls", v2(&project)), &body).await {
                Ok(paywall) => {
                    navigate(
                        &format!("/projects/{project}/paywalls/{}", paywall.id),
                        Default::default(),
                    );
                }
                Err(failure) => {
                    error.set(Some(failure.message));
                    busy.set(false);
                }
            }
        });
    });
    let close = on_close;
    let footer = view! {
        <button type="button" class="btn btn-line" on:click=move |_| close.run(())>"Cancel"</button>
        <button type="button" class="btn btn-dark" disabled=move || busy.get() on:click=move |_| create.run(())>{move || if busy.get() { "Creating…" } else { "Create paywall" }}</button>
    }.into_any();
    view! {
        <Dialog title=format!("Use \u{201c}{}\u{201d}", template.name) footer=footer on_close=on_close>
            {if free_for_field.is_empty() {
                view! {
                    <p class="muted" style="margin: 0">"Every offering already has a paywall, so this one starts without an offering. Attach one before publishing."</p>
                }.into_any()
            } else {
                view! {
                    <Field label="Offering" html_for="pw-offering" hint="The paywall shows this offering's packages. Each offering has one paywall.">
                        <select id="pw-offering" class="select" prop:value=move || offering.get() on:change=move |event| offering.set(event_target_value(&event))>
                            {free_for_field.iter().map(|candidate| view! {
                                <option value=candidate.id.clone()>
                                    {candidate.display_name.clone()}" ("{candidate.lookup_key.clone()}")"{if candidate.is_current { " · default" } else { "" }}
                                </option>
                            }).collect_view()}
                        </select>
                    </Field>
                }.into_any()
            }}
            <Field label="App name" html_for="t-app">
                <input id="t-app" class="input" prop:value=move || app_name.get() on:input=move |event| app_name.set(event_target_value(&event)) />
            </Field>
            <Field label="Accent colour" html_for="t-accent" hint="Leave as is to keep the template's colour.">
                <span style="display: flex; gap: 8px; align-items: center">
                    <input id="t-accent" type="color" prop:value=move || { let value = accent.get(); if value.is_empty() { "#111111".to_string() } else { value } } on:input=move |event| accent.set(event_target_value(&event)) />
                    {move || (!accent.get().is_empty()).then(|| view! {
                        <button type="button" class="linkbtn" on:click=move |_| accent.set(String::new())>"Reset"</button>
                    })}
                </span>
            </Field>
            <div class="two">
                <Field label="Terms URL" html_for="t-terms" hint="Apple requires links to both.">
                    <input id="t-terms" class="input" type="url" placeholder="https://" prop:value=move || terms.get() on:input=move |event| terms.set(event_target_value(&event)) />
                </Field>
                <Field label="Privacy URL" html_for="t-privacy">
                    <input id="t-privacy" class="input" type="url" placeholder="https://" prop:value=move || privacy.get() on:input=move |event| privacy.set(event_target_value(&event)) />
                </Field>
            </div>
            {move || error.get().map(|message| view! { <div class="banner err" role="alert">{message}</div> })}
        </Dialog>
    }
}

fn shown(
    screens: &RwSignal<String>,
    method: &RwSignal<String>,
    packages: &RwSignal<String>,
    tiers: &RwSignal<String>,
) -> Vec<TemplateDef> {
    let screen_list = screens.get();
    let method_list = method.get();
    let package_filter = packages.get();
    let tier_filter = tiers.get();
    TEMPLATES
        .iter()
        .copied()
        .filter(|template| {
            let screens_ok = screen_list.split(',').any(|value| {
                value
                    == if template.screens > 1 {
                        "multiple"
                    } else {
                        "single"
                    }
            });
            let method_ok = method_list
                .split(',')
                .any(|value| value == template.purchase_method);
            let packages_ok = package_filter == "any"
                || if package_filter == "3" {
                    template.packages >= 3
                } else {
                    template.packages == package_filter.parse::<i64>().unwrap_or(-1)
                };
            let tiers_ok = tier_filter == "any"
                || if tier_filter == "2" {
                    template.tiers >= 2
                } else {
                    template.tiers == 1
                };
            screens_ok && method_ok && packages_ok && tiers_ok
        })
        .collect()
}
