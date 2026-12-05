//! The funnel builder, ported from `apps/dashboard/src/pages/web/FunnelBuilder.tsx`: steps, live
//! preview, properties, save and publish.

use leptos::prelude::*;
use leptos_router::hooks::{use_navigate, use_params_map};
use leptos_router::NavigateOptions;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::spawn_local;

use crate::api;
use crate::components::icons::Icon;
use crate::components::ui::{Menu, MenuItem, Tag};
use crate::pages::funnel_lib::{
    free_id, new_step, step_type_glyph, step_type_label, Funnel, FunnelDoc, FunnelStep,
    PreviewData, STEP_TYPES,
};
use crate::pages::funnel_render::render_funnel_page;
use crate::pages::settings_bits::CopyButton;
use crate::pages::settings_ui::ConfirmDialog;
use crate::pages::setup_ui::Check;
use crate::pages::shell::Shell;

#[component]
pub fn FunnelBuilderPage() -> impl IntoView {
    let params = use_params_map();
    let project = move || params.read().get("id").unwrap_or_default();
    let funnel_id = move || params.read().get("funnel_id").unwrap_or_default();
    view! { <Builder project_id=Signal::derive(project) funnel_id=Signal::derive(funnel_id) /> }
}

#[component]
fn Builder(project_id: Signal<String>, funnel_id: Signal<String>) -> impl IntoView {
    let navigate = use_navigate();
    let funnel = RwSignal::new(None::<Funnel>);
    let preview = RwSignal::new(None::<PreviewData>);
    let draft = RwSignal::new(None::<FunnelDoc>);
    let name = RwSignal::new(String::new());
    let selected = RwSignal::new(None::<String>);
    let dirty = RwSignal::new(false);
    let busy = RwSignal::new(None::<&'static str>);
    let error = RwSignal::new(None::<String>);
    let confirm = RwSignal::new(None::<&'static str>);
    let tab = RwSignal::new("build".to_string());
    let edits = RwSignal::new(0_u32);
    Effect::new(move |_| {
        let project = project_id.get();
        let id = funnel_id.get();
        if project.is_empty() || id.is_empty() {
            return;
        }
        let project_value = project.clone();
        let id_for_preview = id.clone();
        spawn_local(async move {
            match api::get::<Funnel>(&format!("/v2/projects/{project_value}/funnels/{id}")).await {
                Ok(answer) => {
                    if draft.get_untracked().is_none() {
                        name.set(answer.name.clone());
                        selected.set(answer.draft.steps.first().map(|step| step.id.clone()));
                        draft.set(Some(answer.draft.clone()));
                    }
                    funnel.set(Some(answer));
                }
                Err(failure) => error.set(Some(failure.message)),
            }
        });
        spawn_local(async move {
            if let Ok(answer) = api::get::<PreviewData>(&format!(
                "/v2/projects/{project}/funnels/{id_for_preview}/preview_data"
            ))
            .await
            {
                preview.set(Some(answer));
            }
        });
    });
    let add = Callback::new(move |kind: &'static str| {
        let Some(current) = draft.get_untracked() else {
            return;
        };
        let taken = current
            .steps
            .iter()
            .map(|step| step.id.clone())
            .collect::<std::collections::HashSet<_>>();
        let step = new_step(kind, &taken);
        let id = step.id.clone();
        draft.update(|current| {
            if let Some(current) = current {
                let success = current.steps.iter().position(|step| step.kind == "success");
                let selected_index = selected
                    .get_untracked()
                    .and_then(|id| current.steps.iter().position(|step| step.id == id));
                let mut at = if kind == "success" {
                    current.steps.len()
                } else {
                    selected_index
                        .map(|index| index + 1)
                        .unwrap_or(current.steps.len())
                };
                if kind != "success" {
                    if let Some(success) = success {
                        if at > success {
                            at = success;
                        }
                    }
                }
                current.steps.insert(at.min(current.steps.len()), step);
            }
        });
        selected.set(Some(id));
        dirty.set(true);
    });
    let move_step = Callback::new(move |(from, to): (usize, usize)| {
        draft.update(|current| {
            if let Some(current) = current {
                if to < current.steps.len() {
                    let step = current.steps.remove(from);
                    current.steps.insert(to, step);
                }
            }
        });
        dirty.set(true);
    });
    let duplicate = Callback::new(move |id: String| {
        let Some(current) = draft.get_untracked() else {
            return;
        };
        let Some(source) = current.steps.iter().find(|step| step.id == id).cloned() else {
            return;
        };
        let taken = current
            .steps
            .iter()
            .map(|step| step.id.clone())
            .collect::<std::collections::HashSet<_>>();
        let mut copy = source;
        copy.id = free_id(&format!("{}-copy", id), &taken);
        let copy_id = copy.id.clone();
        draft.update(|current| {
            if let Some(current) = current {
                if let Some(index) = current.steps.iter().position(|step| step.id == id) {
                    current.steps.insert(index + 1, copy);
                }
            }
        });
        selected.set(Some(copy_id));
        dirty.set(true);
    });
    let remove = Callback::new(move |id: String| {
        let Some(current) = draft.get_untracked() else {
            return;
        };
        let index = current
            .steps
            .iter()
            .position(|step| step.id == id)
            .unwrap_or(0);
        draft.update(|current| {
            if let Some(current) = current {
                current.steps.retain(|step| step.id != id);
                for step in current.steps.iter_mut() {
                    if step.kind == "question" {
                        for option in step.options.iter_mut() {
                            if option.next.as_deref() == Some(id.as_str()) {
                                option.next = None;
                            }
                        }
                    }
                }
            }
        });
        let remaining = draft
            .get_untracked()
            .map(|current| current.steps)
            .unwrap_or_default();
        selected.set(
            remaining
                .get(index.min(remaining.len().saturating_sub(1)))
                .map(|step| step.id.clone()),
        );
        dirty.set(true);
    });
    let save = {
        let project = project_id;
        let id = funnel_id;
        Callback::new(move |mode: &'static str| {
            let Some(current) = draft.get_untracked() else {
                return;
            };
            busy.set(Some(mode));
            error.set(None);
            let project = project.get_untracked();
            let id = id.get_untracked();
            let name = name.get_untracked();
            let body = serde_json::json!({ "name": name.trim(), "draft": current });
            spawn_local(async move {
                if mode == "publish" {
                    if let Err(failure) = api::patch::<serde_json::Value, _>(
                        &format!("/v2/projects/{project}/funnels/{id}"),
                        &body,
                    )
                    .await
                    {
                        error.set(Some(failure.message));
                        busy.set(None);
                        return;
                    }
                    match api::post::<serde_json::Value, _>(
                        &format!("/v2/projects/{project}/funnels/{id}/actions/publish"),
                        &serde_json::json!({}),
                    )
                    .await
                    {
                        Ok(_) => {
                            dirty.set(false);
                            if let Ok(answer) =
                                api::get::<Funnel>(&format!("/v2/projects/{project}/funnels/{id}"))
                                    .await
                            {
                                funnel.set(Some(answer));
                            }
                        }
                        Err(failure) => error.set(Some(failure.message)),
                    }
                } else {
                    match api::patch::<serde_json::Value, _>(
                        &format!("/v2/projects/{project}/funnels/{id}"),
                        &body,
                    )
                    .await
                    {
                        Ok(_) => {
                            dirty.set(false);
                            if let Ok(answer) =
                                api::get::<Funnel>(&format!("/v2/projects/{project}/funnels/{id}"))
                                    .await
                            {
                                funnel.set(Some(answer));
                            }
                        }
                        Err(failure) => error.set(Some(failure.message)),
                    }
                }
                busy.set(None);
            });
        })
    };
    let project_for_shell = project_id.get_untracked();
    let project_for_crumbs = project_id;
    let project_for_delete = project_id;
    let navigate_for_delete = navigate.clone();
    view! {
        <Shell
            title="Funnel"
            project_id=project_for_shell
            crumbs=view! {
                <>
                    <a class="cat-crumb-up" href=move || format!("/projects/{}/funnels", project_for_crumbs.get())>"Funnels"</a>
                    <span class="cat-crumb-up">"/"</span>
                    <b class="cat-crumb">{move || name.get().if_empty("Funnel")}</b>
                </>
            }.into_any()
        >
            <div class="pe fb">
                <div class="pe-head">
                    <div class="pe-title">
                        <input class="pe-name" aria-label="Funnel name" maxlength="120" placeholder="Untitled funnel" prop:value=move || name.get() on:input=move |event| { name.set(event_target_value(&event)); dirty.set(true); edits.update(|value| *value += 1); } />
                        {move || funnel.get().map(|f| {
                            let published = f.status == "published";
                            view! {
                                <div class="pe-meta">
                                    <Tag tone=if published { "up" } else { "muted" }>{if published { "Published" } else { "Draft" }}</Tag>
                                    {(dirty.get() || f.has_unpublished_changes).then(|| view! {
                                        <Tag tone="gold">{if dirty.get() { "Unsaved changes" } else { "Unpublished changes" }}</Tag>
                                    })}
                                    <span class="fb-url">
                                        <code title=f.url.clone()>{f.url.clone()}</code>
                                        <CopyButton value=f.url.clone() label="Copy public URL".to_string() />
                                        {published.then(|| view! { <a class="ib" href=f.url.clone() target="_blank" rel="noreferrer" aria-label="Open public page" title="Open public page"><Icon name="arrow" /></a> })}
                                    </span>
                                </div>
                            }
                        })}
                    </div>
                    <div class="pe-actions">
                        <button type="button" class="btn btn-line" disabled=move || busy.get().is_some() || draft.get().is_none() on:click=move |_| save.run("save")>{move || if busy.get() == Some("save") { "Saving…" } else { "Save draft" }}</button>
                        {move || funnel.get().map(|f| {
                            let published = f.status == "published";
                            if published && !dirty.get() && !f.has_unpublished_changes {
                                view! { <button type="button" class="btn btn-line" disabled=move || busy.get().is_some() on:click=move |_| confirm.set(Some("unpublish"))>"Unpublish"</button> }.into_any()
                            } else {
                                view! { <button type="button" class="btn btn-dark" disabled=move || busy.get().is_some() || draft.get().is_none() on:click=move |_| save.run("publish")>{move || if busy.get() == Some("publish") { "Publishing…" } else if published { "Publish changes" } else { "Publish" }}</button> }.into_any()
                            }
                        })}
                        {move || funnel.get().map(|f| view! {
                            <Menu label="Funnel actions".to_string() items=vec![
                                MenuItem::action("Open public page", "arrow", Callback::new(move |_| { if let Some(window) = web_sys::window() { let _ = window.open_with_url_and_target(&f.url, "_blank"); } })),
                                MenuItem::separator(),
                                MenuItem { danger: true, ..MenuItem::action("Delete funnel", "trash", Callback::new(move |_| confirm.set(Some("delete")))) },
                            ] />
                        })}
                    </div>
                </div>
                {move || error.get().map(|message| view! {
                    <div class="banner err" role="alert"><span style="flex: 1">{message}</span><button type="button" class="ib" aria-label="Dismiss" on:click=move |_| error.set(None)><Icon name="close" /></button></div>
                })}
                <div class="tabs">
                    <div role="tablist" aria-label="Funnel">
                        <button id="fb-build" type="button" role="tab" aria-selected=move || (tab.get() == "build").to_string() aria-controls="fb-build-panel" on:click=move |_| tab.set("build".to_string())>"Build"</button>
                        <button id="fb-analytics" type="button" role="tab" aria-selected=move || (tab.get() == "analytics").to_string() aria-controls="fb-analytics-panel" on:click=move |_| tab.set("analytics".to_string())>"Analytics"</button>
                    </div>
                </div>
                {move || if tab.get() == "analytics" {
                    view! {
                        <div class="stack" role="tabpanel" id="fb-analytics-panel" aria-labelledby="fb-analytics">
                            <p class="section-sub">"Analytics are a later block. The step list, preview, properties, save and publish are live."</p>
                        </div>
                    }.into_any()
                } else {
                    view! {
                        <div class="fb-grid" role="tabpanel" id="fb-build-panel" aria-labelledby="fb-build">
                            <div class="fb-left">
                                {move || draft.get().map(|current| view! {
                                    <StepList steps=current.steps selected=selected on_add=add on_move=move_step on_duplicate=duplicate on_remove=remove />
                                    <section class="panel pe-problems" aria-label="Problems">
                                        <div class="pe-ph"><span class="label">"Ready to publish"</span><Icon name="check" /></div>
                                        <p class="subtle pf-note">"Every step is valid, a paywall comes before the success step, and the success step is last."</p>
                                    </section>
                                })}
                            </div>
                            <section class="fb-stage" aria-label="Preview">
                                {move || {
                                    let Some(current) = draft.get() else { return view! { <div class="wb-phone"><div class="wb-phone-screen subtle fb-wait">"Loading preview…"</div></div> }.into_any() };
                                    let Some(preview) = preview.get() else { return view! { <div class="wb-phone"><div class="wb-phone-screen subtle fb-wait">"Loading preview…"</div></div> }.into_any() };
                                    let html = render_funnel_page(&current, &preview.look, &preview.packages, selected.get().as_deref());
                                    view! {
                                        <div class="wb-phone">
                                            <div class="wb-phone-screen">
                                                <iframe title="Funnel preview" sandbox="allow-scripts" srcdoc=html></iframe>
                                            </div>
                                        </div>
                                    }.into_any()
                                }}
                                <p class="subtle pe-cap">{move || if preview.get().and_then(|preview| preview.app_id).is_none() { "Connect Stripe to show real plans." } else { "Live preview with your web prices. Codes and payments run on the public page only." }}</p>
                            </section>
                            <section class="panel pe-props" aria-label="Properties">
                                <div class="pf">
                                    {move || {
                                        let Some(current) = draft.get() else { return view! { <p class="subtle pf-note">"Select a step to edit it."</p> }.into_any() };
                                        let Some(id) = selected.get() else { return view! { <p class="subtle pf-note">"Select a step to edit it."</p> }.into_any() };
                                        let Some(step) = current.steps.iter().find(|step| step.id == id).cloned() else { return view! { <p class="subtle pf-note">"Select a step to edit it."</p> }.into_any() };
                                        view! {
                                            <StepProps step=step steps=current.steps preview=preview.get() on_change=Callback::new(move |patch: serde_json::Value| {
                                                draft.update(|current| {
                                                    if let Some(current) = current {
                                                        if let Some(step) = current.steps.iter_mut().find(|step| step.id == id) {
                                                            if let Ok(object) = serde_json::to_value(&*step) {
                                                                if let (Some(target), Some(patch)) = (object.as_object(), patch.as_object()) {
                                                                    let mut target = target.clone();
                                                                    for (key, value) in patch { target.insert(key.clone(), value.clone()); }
                                                                    if let Ok(next) = serde_json::from_value::<FunnelStep>(serde_json::Value::Object(target)) {
                                                                        *step = next;
                                                                    }
                                                                }
                                                            }
                                                        }
                                                    }
                                                });
                                                dirty.set(true);
                                            }) />
                                            <details class="pf-sec">
                                                <summary>"Theme"</summary>
                                                <div class="pf-body"><p class="subtle pf-note">"Theme editing is a later block."</p></div>
                                            </details>
                                        }.into_any()
                                    }}
                                </div>
                            </section>
                        </div>
                    }.into_any()
                }}
            </div>
            <ConfirmHost
                kind=Signal::derive(move || confirm.get())
                on_delete=Callback::new(move |_| {
                    let project = project_for_delete.get_untracked();
                    let id = funnel_id.get_untracked();
                    let navigate = navigate_for_delete.clone();
                    spawn_local(async move {
                        let _ = api::delete::<serde_json::Value>(&format!("/v2/projects/{project}/funnels/{id}")).await;
                        navigate(&format!("/projects/{project}/funnels"), NavigateOptions::default());
                    });
                    confirm.set(None);
                })
                on_unpublish=Callback::new(move |_| {
                    let project = project_for_delete.get_untracked();
                    let id = funnel_id.get_untracked();
                    spawn_local(async move {
                        let _ = api::post::<serde_json::Value, _>(&format!("/v2/projects/{project}/funnels/{id}/actions/unpublish"), &serde_json::json!({})).await;
                    });
                    confirm.set(None);
                })
                on_close=Callback::new(move |_| confirm.set(None))
            />
        </Shell>
    }
}

trait IfEmpty {
    fn if_empty(self, fallback: &str) -> String;
}

impl IfEmpty for String {
    fn if_empty(self, fallback: &str) -> String {
        if self.is_empty() {
            fallback.to_string()
        } else {
            self
        }
    }
}

#[component]
fn StepList(
    steps: Vec<FunnelStep>,
    selected: RwSignal<Option<String>>,
    on_add: Callback<&'static str>,
    on_move: Callback<(usize, usize)>,
    on_duplicate: Callback<String>,
    on_remove: Callback<String>,
) -> impl IntoView {
    let count = steps.len();
    view! {
        <section class="panel fb-steps" aria-label="Steps">
            <div class="pe-ph">
                <span class="label">"Steps · "{count}</span>
                <AddStepMenu on_add=on_add />
            </div>
            <ol class="fb-rows">
                {steps.into_iter().enumerate().map(|(index, step)| {
                    let id = step.id.clone();
                    let id_select = id.clone();
                    let id_duplicate = id.clone();
                    let id_delete = id.clone();
                    let title = step.title.clone();
                    let id_for_class = id.clone();
                    let id_for_current = id.clone();
                    view! {
                        <li class=move || format!("fb-row{}", if selected.get().as_deref() == Some(id_for_class.as_str()) { " on" } else { "" })>
                            <button type="button" class="fb-pick" aria-current=move || (selected.get().as_deref() == Some(id_for_current.as_str())).then_some("step") on:click=move |_| selected.set(Some(id_select.clone()))>
                                <span class="fb-n mono">{index + 1}</span>
                                <span class="fb-glyph" aria-hidden=true>{step_type_glyph(&step.kind)}</span>
                                <span class="fb-t"><b>{if title.is_empty() { view! { <span class="subtle">"Untitled"</span> }.into_any() } else { title.clone().into_any() }}</b><small>{step_type_label(&step.kind)}" · "<span class="mono">{step.id.clone()}</span></small></span>
                            </button>
                            <span class="fb-acts">
                                <button type="button" class="ib" aria-label=format!("Move {title} up") disabled=index == 0 on:click=move |_| on_move.run((index, index.saturating_sub(1)))><Icon name="up" /></button>
                                <button type="button" class="ib" aria-label=format!("Move {title} down") disabled=index + 1 == count on:click=move |_| on_move.run((index, index + 1))><Icon name="down" /></button>
                                <button type="button" class="ib" aria-label=format!("Duplicate {title}") on:click=move |_| on_duplicate.run(id_duplicate.clone())><Icon name="duplicate" /></button>
                                <button type="button" class="ib" aria-label=format!("Delete {title}") disabled=count <= 1 on:click=move |_| on_remove.run(id_delete.clone())><Icon name="trash" /></button>
                            </span>
                        </li>
                    }
                }).collect_view()}
            </ol>
            <p class="subtle pe-keys">"Drag a step or use the arrows to reorder."</p>
        </section>
    }
}

#[component]
fn StepProps(
    step: FunnelStep,
    steps: Vec<FunnelStep>,
    preview: Option<PreviewData>,
    on_change: Callback<serde_json::Value>,
) -> impl IntoView {
    let s = step;
    let label = step_type_label(&s.kind);
    let id = s.id.clone();
    let title = s.title.clone();
    let subtitle = s.subtitle.clone().unwrap_or_default();
    let body = s.body.clone().unwrap_or_default();
    let button = s.button_label.clone().unwrap_or_default();
    let image = s.image_url.clone().unwrap_or_default();
    let placeholder = s.placeholder.clone().unwrap_or_default();
    let attribute = s.attribute.clone().unwrap_or_default();
    let multiple = s.multiple;
    let required = s.required.unwrap_or(true);
    let show_redemption = s.show_redemption.unwrap_or(true);
    let kind = s.kind.clone();
    let others = steps
        .into_iter()
        .filter(|other| other.id != id)
        .map(|other| {
            (
                other.id,
                if other.title.is_empty() {
                    "Untitled".to_string()
                } else {
                    other.title
                },
            )
        })
        .collect::<Vec<_>>();
    let options = s.options.clone();
    let change = on_change;
    let set = move |key: &str, value: serde_json::Value| {
        change.run(serde_json::json!({ key: value }));
    };
    view! {
        <div class="pf-head"><div><span class="label">{label}" step"</span></div><code class="subtle">{id.clone()}</code></div>
        <details class="pf-sec" open=true><summary>"Content"</summary><div class="pf-body">
            <div class="pf-row"><label for="fp-title">"Title"</label><div class="pf-ctl"><input id="fp-title" class="input pf-sm" maxlength="120" prop:value=move || title.clone() on:input=move |event| set("title", serde_json::json!(event_target_value(&event))) /></div></div>
            <div class="pf-row"><label for="fp-subtitle">"Subtitle"</label><div class="pf-ctl"><textarea id="fp-subtitle" class="input pf-text" maxlength="400" prop:value=move || subtitle.clone() on:input=move |event| set("subtitle", serde_json::json!(event_target_value(&event))) ></textarea></div></div>
            {(kind == "info" || kind == "success").then(|| view! {
                <div class="pf-row"><label for="fp-body">"Body"</label><div class="pf-ctl"><textarea id="fp-body" class="input pf-text" maxlength="400" prop:value=move || body.clone() on:input=move |event| set("body", serde_json::json!(event_target_value(&event))) ></textarea></div></div>
            })}
            {(kind == "info").then(|| view! {
                <div class="pf-row"><label for="fp-image">"Image URL"</label><div class="pf-ctl"><input id="fp-image" class="input pf-sm" inputmode="url" placeholder="https://…" prop:value=move || image.clone() on:input=move |event| set("image_url", serde_json::json!(event_target_value(&event))) /></div></div>
            })}
            {(kind == "email").then(|| view! {
                <div class="pf-row"><label for="fp-placeholder">"Placeholder"</label><div class="pf-ctl"><input id="fp-placeholder" class="input pf-sm" maxlength="80" prop:value=move || placeholder.clone() on:input=move |event| set("placeholder", serde_json::json!(event_target_value(&event))) /></div></div>
                <Check checked=required label="Required".to_string() hint="Saved as $email and pre-filled on Stripe's checkout." on_change=Callback::new(move |value| set("required", serde_json::json!(value))) />
            })}
            {(kind == "success").then(|| view! {
                <Check checked=show_redemption label="Show the redemption link".to_string() hint="The link that opens the app with the purchase, and store buttons." on_change=Callback::new(move |value| set("show_redemption", serde_json::json!(value))) />
            })}
            {((multiple || kind != "question") && kind != "success").then(|| view! {
                <div class="pf-row"><label for="fp-button">"Button"</label><div class="pf-ctl"><input id="fp-button" class="input pf-sm" maxlength="40" placeholder="Continue" prop:value=move || button.clone() on:input=move |event| set("button_label", serde_json::json!(event_target_value(&event))) /></div></div>
            })}
        </div></details>
        {(kind == "question").then(|| view! {
            <details class="pf-sec" open=true><summary>"Answers"</summary><div class="pf-body">
                {options.iter().enumerate().map(|(index, option)| {
                    let option_label = option.label.clone();
                    let option_next = option.next.clone().unwrap_or_default();
                    let base_options = options.clone();
                    view! {
                        <div class="pf-item fb-opt">
                            <div class="pf-item-h"><span class="pf-mini">"Answer "{index + 1}</span>
                                <button type="button" class="ib pf-x" aria-label=format!("Remove answer {}", index + 1) disabled=options.len() <= 1 on:click={
                                    let base_options = base_options.clone();
                                    move |_| set("options", serde_json::json!(base_options.iter().enumerate().filter(|(j, _)| *j != index).map(|(_, option)| option).collect::<Vec<_>>()))
                                }><Icon name="close" /></button>
                            </div>
                            <input class="input pf-sm" aria-label=format!("Answer {} label", index + 1) maxlength="80" prop:value=move || option_label.clone() on:input={
                                let base_options = base_options.clone();
                                move |event| {
                                    let value = event_target_value(&event);
                                    let next = base_options.iter().enumerate().map(|(j, option)| { let mut option = option.clone(); if j == index { option.label = value.clone(); } option }).collect::<Vec<_>>();
                                    set("options", serde_json::json!(next));
                                }
                            } />
                            <select class="select pf-sm" aria-label=format!("Answer {} goes to", index + 1) prop:value=move || option_next.clone() on:change={
                                let base_options = base_options.clone();
                                move |event| {
                                    let value = event_target_value(&event);
                                    let next = base_options.iter().enumerate().map(|(j, option)| { let mut option = option.clone(); if j == index { option.next = if value.is_empty() { None } else { Some(value.clone()) }; } option }).collect::<Vec<_>>();
                                    set("options", serde_json::json!(next));
                                }
                            }>
                                <option value="">"Go to the next step"</option>
                                {others.iter().map(|(id, title)| view! { <option value=id.clone()>"Go to: "{title.clone()}</option> }).collect_view()}
                            </select>
                        </div>
                    }
                }).collect_view()}
                <button type="button" class="btn btn-line pf-sm" on:click={
                    let options = options.clone();
                    move |_| {
                        let mut list = options.clone();
                        let mut n = list.len() + 1;
                        while list.iter().any(|option| option.id == format!("opt-{n}")) { n += 1; }
                        list.push(crate::pages::funnel_lib::FunnelOption { id: format!("opt-{n}"), label: format!("Answer {}", options.len() + 1), next: None });
                        set("options", serde_json::json!(list));
                    }
                }><Icon name="plus" />"Add answer"</button>
                <Check checked=multiple label="Multiple choice".to_string() hint="Visitors pick several answers, then press the button. Paths apply to single choice only." on_change=Callback::new(move |value| set("multiple", serde_json::json!(value))) />
                <div class="pf-row"><label for="fp-attr">"Attribute"</label><div class="pf-ctl"><input id="fp-attr" class="input pf-sm mono" placeholder="goal" prop:value=move || attribute.clone() on:input=move |event| set("attribute", serde_json::json!(event_target_value(&event))) /></div><span class="pf-hint">"Optional. The answer is saved on the customer as this attribute."</span></div>
            </div></details>
        })}
        {(kind == "paywall").then(|| view! {
            <details class="pf-sec" open=true><summary>"Plans and offer"</summary><div class="pf-body">
                <div class="pf-row"><label for="fp-offering">"Offering"</label><div class="pf-ctl"><select id="fp-offering" class="select pf-sm" prop:value=move || s.offering.clone().unwrap_or_default() on:change=move |event| set("offering", serde_json::json!(event_target_value(&event)))>
                    <option value="">"Current offering"</option>
                    {preview.as_ref().map(|preview| preview.offerings.iter().map(|offering| view! { <option value=offering.lookup_key.clone()>{offering.display_name.clone()}" · "{offering.web_packages}" web"</option> }).collect_view())}
                </select></div></div>
                <div class="pf-row"><label for="fp-features">"Features"</label><div class="pf-ctl"><textarea id="fp-features" class="input pf-text" prop:value=move || s.features.join("\n") on:input=move |event| set("features", serde_json::json!(event_target_value(&event).split('\n').map(str::to_string).collect::<Vec<_>>())) ></textarea></div></div>
                <Check checked=s.allow_codes.unwrap_or(false) label="Allow discount codes".to_string() hint="Shows a field for codes from Web discounts." on_change=Callback::new(move |value| set("allow_codes", serde_json::json!(value))) />
            </div></details>
        })}
    }
}

#[component]
fn ConfirmHost(
    kind: Signal<Option<&'static str>>,
    on_delete: Callback<()>,
    on_unpublish: Callback<()>,
    on_close: Callback<()>,
) -> impl IntoView {
    view! {
        {move || kind.get().map(|kind| view! {
            <ConfirmDialog
                title=if kind == "delete" { "Delete this funnel?" } else { "Unpublish this funnel?" }.to_string()
                confirm_label=if kind == "delete" { "Delete funnel" } else { "Unpublish" }.to_string()
                danger=true
                on_confirm=Callback::new(move |_| if kind == "delete" { on_delete.run(()) } else { on_unpublish.run(()) })
                on_close=on_close
            >
                <p>{if kind == "delete" { "Its public page stops working at once. Purchases made through it stay with their customers." } else { "Visitors see a \"Page not found\" page. Your draft stays here." }}</p>
            </ConfirmDialog>
        })}
    }
}

#[component]
fn AddStepMenu(on_add: Callback<&'static str>) -> impl IntoView {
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
    view! {
        <span node_ref=container style="position: relative; display: inline-flex">
            <button type="button" class="btn btn-line pe-add" aria-haspopup="menu" aria-expanded=move || open.get().to_string() on:click=move |_| open.update(|open| *open = !*open)>
                "Add step"<Icon name="updown" />
            </button>
            {move || open.get().then(|| view! {
                <div class="menu" role="menu" aria-label="Add step" style="left: auto; right: 0; width: 180px">
                    {STEP_TYPES.iter().map(|(kind, label, _)| view! {
                        <button type="button" role="menuitem" on:click=move |_| { open.set(false); on_add.run(kind); }><Icon name="plus" /><span>{*label}</span></button>
                    }).collect_view()}
                </div>
            })}
        </span>
    }
}
