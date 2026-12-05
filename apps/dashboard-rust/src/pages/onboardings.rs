//! Onboardings dashboard pages (Adapty-style flow list, template picker, visual screen editor
//! with live phone preview, validation/publish controls, and funnel drop-off analytics).

use leptos::prelude::*;
use leptos_router::hooks::{use_navigate, use_params_map};
use leptos_router::NavigateOptions;
use serde::Deserialize;
use serde_json::{json, Value};
use wasm_bindgen_futures::spawn_local;

use crate::api::{self, ApiError};
use crate::components::ui::{PageHead, Panel, Tag};
use crate::pages::shell::Shell;

#[derive(Clone, Debug, Default, Deserialize)]
struct OnboardingItem {
    #[serde(default)]
    id: String,
    #[serde(default)]
    identifier: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    placement: Option<String>,
    #[serde(default)]
    status: String,
    #[serde(default)]
    revision: i32,
    #[serde(default)]
    draft: Option<Value>,
    #[serde(default)]
    published: Option<Value>,
}

#[derive(Clone, Debug, Default, Deserialize)]
struct OnboardingListResponse {
    #[serde(default)]
    items: Vec<OnboardingItem>,
}

#[derive(Clone, Debug, Default, Deserialize)]
struct TemplateMeta {
    #[serde(default)]
    id: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    category: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    screen_count: usize,
}

#[derive(Clone, Debug, Default, Deserialize)]
struct TemplatesResponse {
    #[serde(default)]
    items: Vec<TemplateMeta>,
}

#[derive(Clone, Debug, Default, Deserialize)]
struct ScreenMetric {
    #[serde(default)]
    screen_id: String,
    #[serde(default)]
    views: u64,
    #[serde(default)]
    drop_off_rate: f64,
}

#[derive(Clone, Debug, Default, Deserialize)]
struct FunnelReport {
    #[serde(default)]
    started: u64,
    #[serde(default)]
    completed: u64,
    #[serde(default)]
    paywall_opened: u64,
    #[serde(default)]
    converted: u64,
    #[serde(default)]
    completion_rate: f64,
    #[serde(default)]
    conversion_rate: f64,
    #[serde(default)]
    screens: Vec<ScreenMetric>,
}

#[derive(Clone, Debug, Default, Deserialize)]
struct AnalyticsResponse {
    #[serde(default)]
    report: FunnelReport,
}

#[component]
pub fn OnboardingsPage() -> impl IntoView {
    let params = use_params_map();
    view! {
        {move || {
            let project = params.read().get("id").unwrap_or_default();
            let onboarding_id = params.read().get("onboarding_id");
            match onboarding_id {
                Some(oid) if !oid.is_empty() => view! {
                    <OnboardingEditorRoute project_id=project onboarding_id=oid />
                }.into_any(),
                _ => view! {
                    <OnboardingsListRoute project_id=project />
                }.into_any(),
            }
        }}
    }
}

#[component]
fn OnboardingsListRoute(project_id: String) -> impl IntoView {
    let items = RwSignal::new(None::<Vec<OnboardingItem>>);
    let templates = RwSignal::new(Vec::<TemplateMeta>::new());
    let error = RwSignal::new(None::<ApiError>);
    let creating = RwSignal::new(false);
    let new_name = RwSignal::new(String::new());
    let new_placement = RwSignal::new("app_launch".to_string());
    let selected_template = RwSignal::new("fitness_quiz".to_string());
    let busy = RwSignal::new(false);
    let notice = RwSignal::new(None::<String>);
    let reload = RwSignal::new(0u32);

    let pid_load = project_id.clone();
    Effect::new(move |_| {
        let _ = reload.get();
        let pid = pid_load.clone();
        spawn_local(async move {
            let path = format!("/v2/projects/{pid}/onboardings");
            match api::get::<OnboardingListResponse>(&path).await {
                Ok(res) => items.set(Some(res.items)),
                Err(err) => error.set(Some(err)),
            }
            let tpath = format!("/v2/projects/{pid}/onboarding_templates");
            if let Ok(tres) = api::get::<TemplatesResponse>(&tpath).await {
                templates.set(tres.items);
            }
        });
    });

    let pid_create = project_id.clone();
    let navigate = use_navigate();
    let on_create = move |_| {
        let name = new_name.get().trim().to_string();
        if name.is_empty() {
            notice.set(Some("Enter an onboarding name first.".to_string()));
            return;
        }
        let placement = new_placement.get().trim().to_string();
        let template_id = selected_template.get();
        let pid = pid_create.clone();
        let nav = navigate.clone();
        busy.set(true);
        notice.set(None);
        spawn_local(async move {
            let body = json!({
                "name": name,
                "placement": if placement.is_empty() { Value::Null } else { json!(placement) },
                "template_id": template_id,
            });
            match api::post::<OnboardingItem, _>(&format!("/v2/projects/{pid}/onboardings"), &body)
                .await
            {
                Ok(created) => {
                    busy.set(false);
                    creating.set(false);
                    nav(
                        &format!("/projects/{pid}/onboardings/{}", created.id),
                        NavigateOptions::default(),
                    );
                }
                Err(err) => {
                    busy.set(false);
                    notice.set(Some(err.message));
                }
            }
        });
    };

    let pid_shell = project_id.clone();
    let pid_rows = project_id.clone();
    view! {
        <Shell title="Onboardings" project_id=pid_shell>
            <div class="page">
                <PageHead
                    title="Onboardings"
                    sub="Server-driven multi-screen onboarding flows with quizzes, conditional branching, localization and native paywall handoff."
                    actions=view! {
                        <button type="button" class="btn btn-gold" on:click=move |_| creating.set(!creating.get())>
                            "+ New onboarding"
                        </button>
                    }.into_any()
                />

                {move || notice.get().map(|msg| view! {
                    <div class="alert" style="margin-bottom:16px">{msg}</div>
                })}

                {move || {
                    let on_create = on_create.clone();
                    creating.get().then(move || view! {
                    <Panel title="Create onboarding flow">
                        <div style="display:grid;grid-template-columns:1fr 1fr;gap:12px;margin-bottom:14px">
                            <label style="display:flex;flex-direction:column;gap:6px">
                                <span>"Name"</span>
                                <input
                                    class="in"
                                    placeholder="e.g. Launch Personalization Quiz"
                                    prop:value=move || new_name.get()
                                    on:input=move |ev| new_name.set(event_target_value(&ev))
                                />
                            </label>
                            <label style="display:flex;flex-direction:column;gap:6px">
                                <span>"Placement"</span>
                                <input
                                    class="in"
                                    placeholder="app_launch"
                                    prop:value=move || new_placement.get()
                                    on:input=move |ev| new_placement.set(event_target_value(&ev))
                                />
                            </label>
                        </div>
                        <div style="margin-bottom:14px">
                            <div style="font-weight:600;margin-bottom:8px">"Choose a starter template"</div>
                            <div style="display:grid;grid-template-columns:repeat(auto-fill,minmax(220px,1fr));gap:10px">
                                {move || templates.get().into_iter().map(|tpl| {
                                    let tid = tpl.id.clone();
                                    let tid_click = tid.clone();
                                    let active = move || selected_template.get() == tid;
                                    view! {
                                        <button
                                            type="button"
                                            class="card"
                                            style=move || if active() {
                                                "text-align:left;padding:12px;border:1px solid var(--gold);cursor:pointer"
                                            } else {
                                                "text-align:left;padding:12px;cursor:pointer"
                                            }
                                            on:click=move |_| selected_template.set(tid_click.clone())
                                        >
                                            <div style="font-weight:600">{tpl.name}</div>
                                            <div class="muted" style="font-size:12px;margin:4px 0">{format!("{} · {} screens", tpl.category, tpl.screen_count)}</div>
                                            <div class="muted" style="font-size:12px">{tpl.description}</div>
                                        </button>
                                    }
                                }).collect_view()}
                            </div>
                        </div>
                        <div style="display:flex;gap:8px">
                            <button type="button" class="btn btn-gold" disabled=move || busy.get() on:click=on_create>
                                {move || if busy.get() { "Creating…" } else { "Create & open editor" }}
                            </button>
                            <button type="button" class="btn btn-line" on:click=move |_| creating.set(false)>
                                "Cancel"
                            </button>
                        </div>
                    </Panel>
                })
                }}

                {move || match (error.get(), items.get()) {
                    (Some(err), _) => view! {
                        <Panel title="Could not load onboardings">
                            <p class="muted">{err.message}</p>
                        </Panel>
                    }.into_any(),
                    (None, None) => view! {
                        <Panel><p class="muted">"Loading onboardings…"</p></Panel>
                    }.into_any(),
                    (None, Some(list)) if list.is_empty() => view! {
                        <Panel title="No onboardings yet">
                            <p class="muted">"Create your first onboarding flow from a template to personalize your app launch and boost paywall conversion."</p>
                        </Panel>
                    }.into_any(),
                    (None, Some(list)) => {
                        let pid = pid_rows.clone();
                        view! {
                            <Panel title="Onboarding flows" flush=true>
                                <table class="tbl">
                                    <thead>
                                        <tr>
                                            <th>"Name"</th>
                                            <th>"Identifier"</th>
                                            <th>"Placement"</th>
                                            <th>"Status"</th>
                                            <th>"Rev"</th>
                                            <th></th>
                                        </tr>
                                    </thead>
                                    <tbody>
                                        {list.into_iter().map(|item| {
                                            let href = format!("/projects/{pid}/onboardings/{}", item.id);
                                            let is_pub = item.status == "published";
                                            let del_pid = pid.clone();
                                            let del_id = item.id.clone();
                                            view! {
                                                <tr>
                                                    <td><a href=href><b>{item.name}</b></a></td>
                                                    <td><code>{item.identifier}</code></td>
                                                    <td>{item.placement.unwrap_or_else(|| "—".to_string())}</td>
                                                    <td>
                                                        {if is_pub {
                                                            view! { <Tag tone="up">"Published"</Tag> }.into_any()
                                                        } else {
                                                            view! { <Tag tone="muted">"Draft"</Tag> }.into_any()
                                                        }}
                                                    </td>
                                                    <td>{format!("v{}", item.revision)}</td>
                                                    <td style="text-align:right">
                                                        <button
                                                            type="button"
                                                            class="btn btn-line"
                                                            on:click=move |_| {
                                                                let p = del_pid.clone();
                                                                let id = del_id.clone();
                                                                spawn_local(async move {
                                                                    let _ = api::delete::<Value>(&format!("/v2/projects/{p}/onboardings/{id}")).await;
                                                                    reload.update(|n| *n += 1);
                                                                });
                                                            }
                                                        >
                                                            "Delete"
                                                        </button>
                                                    </td>
                                                </tr>
                                            }
                                        }).collect_view()}
                                    </tbody>
                                </table>
                            </Panel>
                        }.into_any()
                    }
                }}
            </div>
        </Shell>
    }
}

#[component]
fn OnboardingEditorRoute(project_id: String, onboarding_id: String) -> impl IntoView {
    let item = RwSignal::new(None::<OnboardingItem>);
    let analytics = RwSignal::new(None::<FunnelReport>);
    let draft_text = RwSignal::new(String::new());
    let name = RwSignal::new(String::new());
    let placement = RwSignal::new(String::new());
    let selected_screen = RwSignal::new(0usize);
    let notice = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);

    let pid_load = project_id.clone();
    let oid_load = onboarding_id.clone();
    Effect::new(move |_| {
        let pid = pid_load.clone();
        let oid = oid_load.clone();
        spawn_local(async move {
            if let Ok(row) =
                api::get::<OnboardingItem>(&format!("/v2/projects/{pid}/onboardings/{oid}")).await
            {
                name.set(row.name.clone());
                placement.set(row.placement.clone().unwrap_or_default());
                let doc = row
                    .draft
                    .clone()
                    .or_else(|| row.published.clone())
                    .unwrap_or_else(|| json!({}));
                draft_text.set(serde_json::to_string_pretty(&doc).unwrap_or_default());
                item.set(Some(row));
            }
            if let Ok(an) = api::get::<AnalyticsResponse>(&format!(
                "/v2/projects/{pid}/onboardings/{oid}/analytics?days=30"
            ))
            .await
            {
                analytics.set(Some(an.report));
            }
        });
    });

    let pid_save = project_id.clone();
    let oid_save = onboarding_id.clone();
    let on_save = move |_| {
        let parsed: Result<Value, _> = serde_json::from_str(&draft_text.get());
        let Ok(doc) = parsed else {
            notice.set(Some("Draft JSON is not valid JSON.".to_string()));
            return;
        };
        let pid = pid_save.clone();
        let oid = oid_save.clone();
        let n = name.get();
        let pl = placement.get();
        busy.set(true);
        notice.set(None);
        spawn_local(async move {
            let body = json!({
                "name": n,
                "placement": if pl.trim().is_empty() { Value::Null } else { json!(pl.trim()) },
                "draft": doc,
            });
            match api::post::<OnboardingItem, _>(
                &format!("/v2/projects/{pid}/onboardings/{oid}"),
                &body,
            )
            .await
            {
                Ok(updated) => {
                    item.set(Some(updated));
                    notice.set(Some("Draft saved.".to_string()));
                }
                Err(err) => notice.set(Some(err.message)),
            }
            busy.set(false);
        });
    };

    let pid_pub = project_id.clone();
    let oid_pub = onboarding_id.clone();
    let on_publish = move |_| {
        let pid = pid_pub.clone();
        let oid = oid_pub.clone();
        busy.set(true);
        notice.set(None);
        spawn_local(async move {
            match api::post_empty::<OnboardingItem>(&format!(
                "/v2/projects/{pid}/onboardings/{oid}/actions/publish"
            ))
            .await
            {
                Ok(updated) => {
                    item.set(Some(updated));
                    notice.set(Some("Published to SDKs.".to_string()));
                }
                Err(err) => notice.set(Some(err.message)),
            }
            busy.set(false);
        });
    };

    let pid_shell = project_id.clone();
    let back_href = format!("/projects/{project_id}/onboardings");
    view! {
        <Shell title="Onboarding Editor" project_id=pid_shell>
            <div class="page">
                <PageHead
                    title="Onboarding Editor"
                    sub="Edit screens, localization and conditional transitions, preview live, then publish to Flutter & mobile SDKs."
                    actions=view! {
                        <a href=back_href class="btn btn-line">"← All onboardings"</a>
                        <button type="button" class="btn btn-line" disabled=move || busy.get() on:click=on_save>
                            "Save draft"
                        </button>
                        <button type="button" class="btn btn-gold" disabled=move || busy.get() on:click=on_publish>
                            "Publish"
                        </button>
                    }.into_any()
                />

                {move || notice.get().map(|m| view! { <div class="alert" style="margin-bottom:14px">{m}</div> })}

                <div style="display:grid;grid-template-columns:1.2fr 1fr;gap:16px;align-items:start">
                    <div style="display:flex;flex-direction:column;gap:16px">
                        <Panel title="Settings">
                            <div style="display:grid;grid-template-columns:1fr 1fr;gap:12px">
                                <label style="display:flex;flex-direction:column;gap:6px">
                                    <span>"Flow name"</span>
                                    <input class="in" prop:value=move || name.get() on:input=move |ev| name.set(event_target_value(&ev)) />
                                </label>
                                <label style="display:flex;flex-direction:column;gap:6px">
                                    <span>"Placement"</span>
                                    <input class="in" prop:value=move || placement.get() on:input=move |ev| placement.set(event_target_value(&ev)) />
                                </label>
                            </div>
                        </Panel>

                        <Panel title="Onboarding Document JSON (screens, transitions, localizations)">
                            <textarea
                                class="in"
                                style="width:100%;min-height:420px;font-family:monospace;font-size:12px;line-height:1.5"
                                prop:value=move || draft_text.get()
                                on:input=move |ev| draft_text.set(event_target_value(&ev))
                            />
                        </Panel>
                    </div>

                    <div style="display:flex;flex-direction:column;gap:16px">
                        <Panel title="Live Phone Preview">
                            {move || {
                                let parsed: Value = serde_json::from_str(&draft_text.get()).unwrap_or(Value::Null);
                                let screens = parsed.get("screens").and_then(Value::as_array).cloned().unwrap_or_default();
                                let default_loc = parsed.get("default_locale").and_then(Value::as_str).unwrap_or("en_US");
                                let strings = parsed
                                    .get("localizations")
                                    .and_then(|l| l.get(default_loc))
                                    .and_then(Value::as_object)
                                    .cloned()
                                    .unwrap_or_default();
                                let idx = selected_screen.get().min(screens.len().saturating_sub(1));
                                let screen = screens.get(idx).cloned();
                                let tr = move |key: &str| -> String {
                                    strings.get(key).and_then(Value::as_str).unwrap_or(key).to_string()
                                };
                                view! {
                                    <div style="display:flex;flex-wrap:wrap;gap:6px;margin-bottom:12px">
                                        {screens.iter().enumerate().map(|(i, sc)| {
                                            let label = sc.get("id").and_then(Value::as_str).unwrap_or("screen").to_string();
                                            view! {
                                                <button
                                                    type="button"
                                                    class=move || if selected_screen.get() == i { "btn btn-gold" } else { "btn btn-line" }
                                                    on:click=move |_| selected_screen.set(i)
                                                >
                                                    {format!("{}. {}", i + 1, label)}
                                                </button>
                                            }
                                        }).collect_view()}
                                    </div>
                                    <div style="margin:0 auto;max-width:300px;min-height:420px;border:2px solid #27272a;border-radius:28px;padding:24px 18px;background:#0a0a0a;color:#fff;display:flex;flex-direction:column;justify-content:space-between">
                                        {match screen {
                                            None => view! { <p class="muted">"Add a screen in the JSON editor to preview."</p> }.into_any(),
                                            Some(sc) => {
                                                let title = sc.get("title_key").and_then(Value::as_str).map(&tr).unwrap_or_default();
                                                let sub = sc.get("subtitle_key").and_then(Value::as_str).map(&tr).unwrap_or_default();
                                                let cta = sc.get("cta_label_key").and_then(Value::as_str).map(&tr).unwrap_or_else(|| "Continue".to_string());
                                                let kind = sc.get("kind").and_then(Value::as_str).unwrap_or("screen").to_string();
                                                view! {
                                                    <div>
                                                        <div style="font-size:11px;color:#f7b500;text-transform:uppercase;margin-bottom:8px">{kind}</div>
                                                        <h3 style="margin:0 0 8px;font-size:20px">{title}</h3>
                                                        {(!sub.is_empty()).then(|| view! { <p style="color:#a1a1aa;font-size:13px;margin:0 0 16px">{sub}</p> })}
                                                    </div>
                                                    <div style="background:#f7b500;color:#0a0a0a;text-align:center;padding:12px;border-radius:12px;font-weight:700">
                                                        {cta}
                                                    </div>
                                                }.into_any()
                                            }
                                        }}
                                    </div>
                                }
                            }}
                        </Panel>

                        <Panel title="Funnel Analytics (Last 30 days)">
                            {move || match analytics.get() {
                                None => view! { <p class="muted">"Loading funnel analytics…"</p> }.into_any(),
                                Some(rep) => view! {
                                    <div style="display:grid;grid-template-columns:repeat(4,1fr);gap:8px;margin-bottom:12px">
                                        <div class="card" style="padding:10px"><div class="muted" style="font-size:11px">"Started"</div><b>{rep.started}</b></div>
                                        <div class="card" style="padding:10px"><div class="muted" style="font-size:11px">"Completed"</div><b>{format!("{} ({:.0}%)", rep.completed, rep.completion_rate * 100.0)}</b></div>
                                        <div class="card" style="padding:10px"><div class="muted" style="font-size:11px">"Paywall"</div><b>{rep.paywall_opened}</b></div>
                                        <div class="card" style="padding:10px"><div class="muted" style="font-size:11px">"Converted"</div><b>{format!("{} ({:.0}%)", rep.converted, rep.conversion_rate * 100.0)}</b></div>
                                    </div>
                                    <table class="tbl">
                                        <thead><tr><th>"Screen"</th><th>"Views"</th><th>"Drop-off"</th></tr></thead>
                                        <tbody>
                                            {rep.screens.into_iter().map(|s| view! {
                                                <tr>
                                                    <td><code>{s.screen_id}</code></td>
                                                    <td>{s.views}</td>
                                                    <td>{format!("{:.1}%", s.drop_off_rate * 100.0)}</td>
                                                </tr>
                                            }).collect_view()}
                                        </tbody>
                                    </table>
                                }.into_any(),
                            }}
                        </Panel>
                    </div>
                </div>
            </div>
        </Shell>
    }
}
