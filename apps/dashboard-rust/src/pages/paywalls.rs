//! Paywalls, ported from `apps/dashboard/src/pages/paywalls/Paywalls.tsx`: the page head, the empty
//! state with its three ways to start, and the table of paywalls once there are any. Data:
//! `GET …/paywalls` plus one detail each (components and offering) and `GET …/paywalls/ai` for the
//! "Generate with AI" card.

use leptos::prelude::*;
use leptos_router::hooks::{use_navigate, use_params_map};
use leptos_router::NavigateOptions;
use wasm_bindgen_futures::spawn_local;

use crate::api;
use crate::api::ApiError;
use crate::components::icons::Icon;
use crate::components::ui::{Dialog, Field, Tag};
use crate::fmt;
use crate::pages::catalog::v2;
use crate::pages::paywall_lib::{self, free_offerings, status, Offering, Paywall};
use crate::pages::shell::Shell;

#[component]
pub fn PaywallsPage() -> impl IntoView {
    let params = use_params_map();
    view! {
        {move || {
            let project = params.read().get("id").unwrap_or_default();
            view! { <PaywallsRoute project_id=project /> }
        }}
    }
}

#[component]
fn PaywallsRoute(project_id: String) -> impl IntoView {
    let paywalls = RwSignal::new(None::<Vec<Paywall>>);
    let offerings = RwSignal::new(Vec::<Offering>::new());
    let error = RwSignal::new(None::<ApiError>);
    let can_ai = RwSignal::new(false);
    let scratch = RwSignal::new(false);
    let ai_open = RwSignal::new(false);

    let project_for_list = project_id.clone();
    Effect::new(move |_| {
        let path = project_for_list.clone();
        spawn_local(async move {
            match paywall_lib::paywalls(&path).await {
                Ok(items) => paywalls.set(Some(items)),
                Err(failure) => error.set(Some(failure)),
            }
        });
    });

    let project_for_ai = project_id.clone();
    Effect::new(move |_| {
        let path = project_for_ai.clone();
        spawn_local(async move {
            if let Ok(answer) = paywall_lib::ai(&path).await {
                can_ai.set(answer.available);
            }
        });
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

    let project_for_shell = project_id.clone();
    let project_for_link = project_id.clone();
    let project_for_menu = project_id.clone();
    let project_for_new = project_id.clone();
    let project_for_ai_dialog = project_id.clone();
    view! {
        <Shell title="Paywalls" project_id=project_for_shell>
            <div class="page">
                <div class="head">
                    <div>
                        <h1>"Paywalls"</h1>
                        <p>"Native paywalls your app shows with RevenueCatUI's PaywallView. Change them here without an app release."</p>
                    </div>
                    {move || {
                        let rows = paywalls.get().unwrap_or_default();
                        if rows.is_empty() {
                            return ().into_any();
                        }
                        view! {
                            <div class="actions">
                                {can_ai.get().then(|| view! {
                                    <button type="button" class="btn btn-line" on:click=move |_| ai_open.set(true)><Icon name="spark" />"Generate with AI"</button>
                                })}
                                <DropButton project_id=project_for_menu.clone() on_scratch=Callback::new(move |_| scratch.set(true)) />
                            </div>
                        }.into_any()
                    }}
                </div>
                {move || match (error.get(), paywalls.get()) {
                    (Some(failure), _) => view! {
                        <div class="banner err" role="alert">"Paywalls could not be loaded: "{failure.message}</div>
                    }.into_any(),
                    (None, None) => view! {
                        <div class="panel pb subtle">"Loading…"</div>
                    }.into_any(),
                    (None, Some(items)) if items.is_empty() => empty_state(
                            project_for_link.clone(),
                            can_ai.get(),
                            Callback::new(move |_| scratch.set(true)),
                            Callback::new(move |_| ai_open.set(true)),
                        ).into_any(),
                    (None, Some(items)) => {
                        let mut rows = items;
                        rows.sort_by(|a, b| b.created_at.partial_cmp(&a.created_at).unwrap_or(std::cmp::Ordering::Equal));
                        view! { <PaywallTable rows=rows project_id=project_for_link.clone() /> }.into_any()
                    }
                }}
            </div>
            {move || scratch.get().then(|| {
                let list = paywalls.get().unwrap_or_default();
                let free = free_offerings(&offerings.get(), &list);
                view! {
                    <NewPaywallDialog
                        project_id=project_for_new.clone()
                        offerings=free
                        on_close=Callback::new(move |_| scratch.set(false))
                    />
                }
            })}
            {move || ai_open.get().then(|| {
                let list = paywalls.get().unwrap_or_default();
                let free = free_offerings(&offerings.get(), &list);
                view! {
                    <GeneratePaywallDialog
                        project_id=project_for_ai_dialog.clone()
                        offerings=free
                        on_close=Callback::new(move |_| ai_open.set(false))
                    />
                }
            })}
        </Shell>
    }
}

/// "New paywall" → From scratch: pick an offering with no paywall (`Paywalls.tsx`).
#[component]
fn NewPaywallDialog(
    project_id: String,
    offerings: Vec<Offering>,
    on_close: Callback<()>,
) -> impl IntoView {
    let initial = offerings
        .first()
        .map(|offering| offering.id.clone())
        .unwrap_or_default();
    let offering = RwSignal::new(initial);
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let navigate = use_navigate();
    let project = project_id.clone();
    let create = Callback::new(move |()| {
        if busy.get_untracked() {
            return;
        }
        let chosen = offering.get_untracked();
        if chosen.is_empty() {
            return;
        }
        busy.set(true);
        error.set(None);
        let project = project.clone();
        let navigate = navigate.clone();
        spawn_local(async move {
            match api::post::<Paywall, _>(
                &format!("{}/paywalls", v2(&project)),
                &serde_json::json!({ "offering_id": chosen }),
            )
            .await
            {
                Ok(paywall) => navigate(
                    &format!("/projects/{project}/paywalls/{}", paywall.id),
                    Default::default(),
                ),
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
        <button type="button" class="btn btn-dark" disabled=move || busy.get() || offering.get().is_empty() on:click=move |_| create.run(())>{move || if busy.get() { "Creating…" } else { "Create" }}</button>
    }.into_any();
    let project_for_offerings = project_id.clone();
    view! {
        <Dialog title="New paywall".to_string() footer=footer on_close=on_close>
            {if offerings.is_empty() {
                view! {
                    <p class="muted" style="margin: 0">
                        "Every offering already has a paywall. "
                        <a class="ul" href=format!("/projects/{project_for_offerings}/product-catalog/offerings")>"Create an offering"</a>
                        " first."
                    </p>
                }.into_any()
            } else {
                view! {
                    <Field label="Offering" html_for="pw-offering" hint="The paywall shows this offering's packages. Each offering has one paywall.">
                        <select id="pw-offering" class="select" prop:value=move || offering.get() on:change=move |event| offering.set(event_target_value(&event))>
                            {offerings.iter().map(|candidate| view! {
                                <option value=candidate.id.clone()>
                                    {candidate.display_name.clone()}" ("{candidate.lookup_key.clone()}")"{if candidate.is_current { " · default" } else { "" }}
                                </option>
                            }).collect_view()}
                        </select>
                    </Field>
                }.into_any()
            }}
            {move || error.get().map(|message| view! { <div class="banner err" role="alert">{message}</div> })}
        </Dialog>
    }
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct GenerationWarning {
    #[serde(default)]
    message: String,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct Generation {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub components_config: serde_json::Value,
    #[serde(default)]
    pub components_localizations: serde_json::Value,
    #[serde(default)]
    pub default_locale: Option<String>,
    #[serde(default)]
    pub provider: String,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub fixes: Vec<String>,
    #[serde(default)]
    pub notes: Vec<String>,
    #[serde(default)]
    pub warnings: Vec<GenerationWarning>,
}

const AI_EXAMPLES: [&str; 3] = [
    "A calm sleep and meditation app. Explain the 7-day free trial, yearly plan first.",
    "A photo editor for creators. Bold, dark, three benefits with icons.",
    "A language learning app with a limited-time 50% off yearly offer.",
];

fn ai_error(failure: &ApiError) -> String {
    if !failure.body.is_object() {
        if failure.status == 429 {
            return "Too many generations right now. Wait a minute and try again.".to_string();
        }
        if failure.status >= 500 {
            return "The AI service did not answer. Try again in a moment.".to_string();
        }
    }
    failure.message.clone()
}

/// "Generate with AI" (`AiDialog.tsx`): the server drafts a paywall, which is created only on "Create paywall".
#[component]
pub fn GeneratePaywallDialog(
    project_id: String,
    offerings: Vec<Offering>,
    on_close: Callback<()>,
    #[prop(optional)] on_apply: Option<Callback<(Generation, String)>>,
    #[prop(optional)] hide_offering: bool,
) -> impl IntoView {
    let prompt = RwSignal::new(String::new());
    let app_name = RwSignal::new(String::new());
    let colors = RwSignal::new(Vec::<String>::new());
    let offering = RwSignal::new(
        offerings
            .first()
            .map(|offering| offering.id.clone())
            .unwrap_or_default(),
    );
    let busy = RwSignal::new(None::<&'static str>);
    let error = RwSignal::new(None::<String>);
    let output = RwSignal::new(None::<Generation>);
    let navigate = use_navigate();
    let project = project_id.clone();
    let generate = Callback::new(move |()| {
        if busy.get_untracked().is_some() {
            return;
        }
        let text = prompt.get_untracked().trim().to_string();
        if text.chars().count() < 3 {
            error.set(Some("Describe the paywall in a few words.".to_string()));
            return;
        }
        busy.set(Some("gen"));
        error.set(None);
        let project = project.clone();
        let app = app_name.get_untracked().trim().to_string();
        let brand = colors.get_untracked();
        let chosen = offering.get_untracked();
        spawn_local(async move {
            let mut body = serde_json::json!({ "prompt": text });
            if !app.is_empty() {
                body["app_name"] = serde_json::json!(app);
            }
            if !brand.is_empty() {
                body["brand_colors"] = serde_json::json!(brand);
            }
            if !chosen.is_empty() {
                body["offering_id"] = serde_json::json!(chosen);
            }
            match api::post::<Generation, _>(&format!("{}/paywalls/generate", v2(&project)), &body)
                .await
            {
                Ok(answer) => output.set(Some(answer)),
                Err(failure) => error.set(Some(ai_error(&failure))),
            }
            busy.set(None);
        });
    });
    let project_for_create = project_id.clone();
    let navigate_for_create = navigate.clone();
    let create = Callback::new(move |()| {
        let Some(generated) = output.get_untracked() else {
            return;
        };
        if busy.get_untracked().is_some() {
            return;
        }
        if let Some(on_apply) = on_apply {
            on_apply.run((generated, offering.get_untracked()));
            on_close.run(());
            return;
        }
        busy.set(Some("save"));
        error.set(None);
        let project = project_for_create.clone();
        let navigate = navigate_for_create.clone();
        let chosen = offering.get_untracked();
        spawn_local(async move {
            let mut body = serde_json::json!({
                "name": generated.name.clone().unwrap_or_else(|| "AI paywall".to_string()),
                "components_config": generated.components_config,
                "components_localizations": generated.components_localizations,
                "default_locale": generated.default_locale.unwrap_or_else(|| "en_US".to_string()),
            });
            if !chosen.is_empty() {
                body["offering_id"] = serde_json::json!(chosen);
            }
            match api::post::<Paywall, _>(&format!("{}/paywalls", v2(&project)), &body).await {
                Ok(paywall) => navigate(
                    &format!("/projects/{project}/paywalls/{}", paywall.id),
                    Default::default(),
                ),
                Err(failure) => {
                    error.set(Some(failure.message));
                    busy.set(None);
                }
            }
        });
    });
    let close = on_close;
    let footer = view! {
        <button type="button" class="btn btn-line" on:click=move |_| close.run(())>"Cancel"</button>
        {move || output.get().is_some().then(|| view! {
            <button type="button" class="btn btn-line" disabled=move || busy.get().is_some() on:click=move |_| generate.run(())><Icon name="refresh" />"Try again"</button>
        })}
        {move || if output.get().is_some() {
            view! {
                <button type="button" class="btn btn-dark" disabled=move || busy.get().is_some() on:click=move |_| create.run(())>
                    {move || if busy.get() == Some("save") { "Creating…" } else if on_apply.is_some() { "Use as draft" } else { "Create paywall" }}
                </button>
            }.into_any()
        } else {
            view! {
                <button type="button" class="btn btn-dark" disabled=move || busy.get().is_some() on:click=move |_| generate.run(())>
                    <Icon name="spark" />
                    {move || if busy.get() == Some("gen") { "Generating…" } else { "Generate" }}
                </button>
            }.into_any()
        }}
    }.into_any();
    let offerings_for_field = offerings.clone();
    view! {
        <Dialog title="Generate a paywall with AI".to_string() footer=footer on_close=on_close>
            <div class="pw-ai">
                <div class="pw-ai-form">
                    <Field label="Describe the paywall" html_for="ai-prompt" hint="Who the app is for, the offer (trial, discount) and the tone.">
                        <textarea id="ai-prompt" class="textarea" rows="5" maxlength="2000" prop:value=move || prompt.get() on:input=move |event| prompt.set(event_target_value(&event)) placeholder=AI_EXAMPLES[0]></textarea>
                    </Field>
                    <div class="pw-ai-ex">
                        {AI_EXAMPLES.into_iter().map(|example| view! {
                            <button type="button" class="chip" on:click=move |_| prompt.set(example.to_string())>{example.split('.').next().unwrap_or_default()}</button>
                        }).collect_view()}
                    </div>
                    <Field label="App name" html_for="ai-app">
                        <input id="ai-app" class="input" maxlength="80" placeholder="Optional" prop:value=move || app_name.get() on:input=move |event| app_name.set(event_target_value(&event)) />
                    </Field>
                    <div class="field">
                        <label>"Brand colours"</label>
                        <div style="display: flex; gap: 8px; align-items: center">
                            {move || colors.get().into_iter().enumerate().map(|(index, color)| {
                                let labels = ["Accent colour", "Background colour", "Text colour"];
                                let label = labels.get(index).copied().unwrap_or("Colour");
                                view! {
                                    <span class="pw-swatch">
                                        <input type="color" aria-label=label prop:value=color.clone() on:input=move |event| {
                                            let value = event_target_value(&event);
                                            colors.update(|list| { if let Some(item) = list.get_mut(index) { *item = value; } });
                                        } />
                                        {(index + 1 == colors.get().len()).then(|| view! {
                                            <button type="button" class="ib" aria-label="Remove colour" on:click=move |_| colors.update(|list| { list.pop(); })><Icon name="close" /></button>
                                        })}
                                    </span>
                                }
                            }).collect_view()}
                            {move || (colors.get().len() < 3).then(|| view! {
                                <button type="button" class="btn btn-ghost" on:click=move |_| {
                                    let defaults = ["#2563eb", "#ffffff", "#111111"];
                                    let next = defaults[colors.get().len()].to_string();
                                    colors.update(|list| list.push(next));
                                }>
                                    <Icon name="plus" />
                                    {["Accent", "Background", "Text"][colors.get().len()]}
                                </button>
                            })}
                        </div>
                        <span class="hint">"Optional. Accent first, then background and text; without them the model picks."</span>
                    </div>
                    {(!hide_offering && !offerings_for_field.is_empty()).then(|| view! {
                        <Field label="Offering" html_for="ai-offering" hint="The paywall shows this offering's packages. Each offering has one paywall.">
                            <select id="ai-offering" class="select" prop:value=move || offering.get() on:change=move |event| offering.set(event_target_value(&event))>
                                {offerings_for_field.iter().map(|candidate| view! {
                                    <option value=candidate.id.clone()>
                                        {candidate.display_name.clone()}" ("{candidate.lookup_key.clone()}")"{if candidate.is_current { " · default" } else { "" }}
                                    </option>
                                }).collect_view()}
                            </select>
                        </Field>
                    })}
                    {move || error.get().map(|message| view! { <div class="banner err" role="alert">{message}</div> })}
                    {move || output.get().map(|generated| {
                        let notes = generated.notes.into_iter().chain(generated.warnings.into_iter().map(|warning| warning.message)).collect::<Vec<_>>();
                        view! {
                            <div class="pw-ai-notes" aria-label="What was fixed">
                                <span class="label">"Draft from "{generated.provider}" · "{generated.model}</span>
                                {if generated.fixes.is_empty() {
                                    view! { <p class="subtle">"The model's answer needed no repairs."</p> }.into_any()
                                } else {
                                    view! { <ul>{generated.fixes.into_iter().map(|fix| view! { <li>{fix}</li> }).collect_view()}</ul> }.into_any()
                                }}
                                {(!notes.is_empty()).then(|| view! {
                                    <ul aria-label="Notes">{notes.into_iter().map(|note| view! { <li>{note}</li> }).collect_view()}</ul>
                                })}
                            </div>
                        }
                    })}
                </div>
                <div class="pw-ai-prev">
                    {move || if output.get().is_some() {
                        view! { <div class="pw-ai-wait"><Icon name="phone" /><span>"The draft is ready. Its phone preview is not drawn by the Rust dashboard yet; create it to edit it in the paywall editor."</span></div> }.into_any()
                    } else if busy.get() == Some("gen") {
                        view! { <div class="pw-ai-wait"><span class="live"></span>"Reading the brief, drafting and checking your paywall…"</div> }.into_any()
                    } else {
                        view! { <div class="pw-ai-wait"><Icon name="phone" />"The preview shows here."</div> }.into_any()
                    }}
                </div>
            </div>
        </Dialog>
    }
}

/// "New paywall": the primary button and its short menu (`DropButton` in Paywalls.tsx).
#[component]
fn DropButton(project_id: String, on_scratch: Callback<()>) -> impl IntoView {
    let open = RwSignal::new(false);
    let navigate = use_navigate();
    let project_for_template = project_id.clone();
    view! {
        <span style="position: relative; display: inline-flex;">
            <button
                type="button"
                class="btn btn-dark"
                aria-haspopup="menu"
                aria-expanded=move || open.get().to_string()
                on:click=move |_| open.update(|open| *open = !*open)
            >
                "New paywall"
                <Icon name="updown" />
            </button>
            {move || open.get().then(|| {
                let project = project_for_template.clone();
                let navigate = navigate.clone();
                view! {
                    <div class="menu" role="menu" aria-label="New paywall" style="left: auto; right: 0; width: 220px;">
                        <button type="button" role="menuitem" on:click=move |_| {
                            open.set(false);
                            navigate(&format!("/projects/{project}/paywalls/templates"), NavigateOptions::default());
                        }>
                            <Icon name="layers" />
                            <span>"From a template"</span>
                        </button>
                        <button type="button" role="menuitem" on:click=move |_| {
                            open.set(false);
                            on_scratch.run(());
                        }>
                            <Icon name="plus" />
                            <span>"From scratch"</span>
                        </button>
                    </div>
                }
            })}
        </span>
    }
}

fn empty_state(
    project_id: String,
    can_ai: bool,
    on_scratch: Callback<()>,
    on_ai: Callback<()>,
) -> AnyView {
    let count = if can_ai { 3 } else { 2 };
    let project_for_template = project_id.clone();
    view! {
        <section class="panel pw-empty" aria-label="Start a paywall">
            <div class="pw-empty-h">
                <svg width="120" height="92" viewBox="0 0 120 92" aria-hidden="true" class="pw-phones">
                    <g fill="var(--panel)" stroke="var(--fg-3)" stroke-width="1.25">
                        <rect x="18" y="16" width="34" height="66" transform="rotate(-12 35 49)"></rect>
                        <rect x="68" y="16" width="34" height="66" transform="rotate(12 85 49)"></rect>
                        <rect x="43" y="8" width="34" height="70"></rect>
                    </g>
                    <path d="M55 70h10" stroke="var(--fg-3)" stroke-width="1.25"></path>
                    <rect x="57" y="20" width="6" height="6" fill="var(--accent)"></rect>
                </svg>
                <h2>"No paywalls yet"</h2>
                <p>"A paywall is the screen that sells your offering. Apps that show PaywallView pick up what you publish here on their next launch."</p>
            </div>
            <div class="pw-starts" style=format!("grid-template-columns: repeat({count}, minmax(0, 1fr));")>
                <div class="pw-start">
                    <span class="pw-start-i"><Icon name="layers" /></span>
                    <h3>"Use a template"</h3>
                    <p>"Ten layouts built on 2026 conversion research. Pick one, then make it yours."</p>
                    <div><a class="btn btn-dark" href=format!("/projects/{project_for_template}/paywalls/templates")>"Select template"</a></div>
                </div>
                <div class="pw-start">
                    <span class="pw-start-i"><Icon name="plus" /></span>
                    <h3>"Start from scratch"</h3>
                    <p>"A headline, your offering's packages and a purchase button, ready to build on."</p>
                    <div><button type="button" class="btn btn-line" on:click=move |_| on_scratch.run(())>"Create paywall"</button></div>
                </div>
                {can_ai.then(|| view! {
                    <div class="pw-start">
                        <span class="pw-start-i"><Icon name="spark" /></span>
                        <h3>"Generate with AI"</h3>
                        <p>"Describe your app and the offer; get a paywall you can edit."</p>
                        <div><button type="button" class="btn btn-line" on:click=move |_| on_ai.run(())>"Generate paywall"</button></div>
                    </div>
                })}
            </div>
        </section>
    }
    .into_any()
}

#[component]
fn PaywallTable(rows: Vec<Paywall>, project_id: String) -> impl IntoView {
    let navigate = use_navigate();
    let rows = rows
        .into_iter()
        .map(|paywall| {
            let path = format!(
                "/projects/{}/paywalls/{}",
                project_id,
                crate::fmt::encode_uri_component(&paywall.id)
            );
            let navigate_click = navigate.clone();
            let navigate_key = navigate.clone();
            let path_click = path.clone();
            let path_key = path.clone();
            let name = match paywall.name.clone() {
                Some(name) => name.into_any(),
                None => view! { <span class="subtle">"Untitled"</span> }.into_any(),
            };
            let offering = match &paywall.offering {
                Some(offering) => view! { <code>{offering.lookup_key.clone()}</code> }.into_any(),
                None => view! { <span class="subtle">"None"</span> }.into_any(),
            };
            let (label, tone) = status(&paywall);
            let published = paywall
                .published_at
                .map(fmt::date)
                .unwrap_or_else(|| "—".to_string());
            view! {
                <tr class="row" tabindex="0" on:click=move |_| navigate_click(&path_click, Default::default()) on:keydown=move |event| {
                    if event.key() == "Enter" {
                        navigate_key(&path_key, Default::default());
                    }
                }>
                    <td class=" ">{name}</td>
                    <td class=" ">{offering}</td>
                    <td class=" "><Tag tone=tone>{label}</Tag></td>
                    <td class=" ">{published}</td>
                </tr>
            }
        })
        .collect_view();
    view! {
        <div class="panel tbl">
            <table>
                <thead><tr><th>"Name"</th><th>"Offering"</th><th>"Status"</th><th>"Published"</th></tr></thead>
                <tbody>{rows}</tbody>
            </table>
        </div>
    }
}
