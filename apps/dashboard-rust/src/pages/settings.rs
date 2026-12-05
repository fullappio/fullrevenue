//! Project settings, ported from `apps/dashboard/src/pages/setup/ProjectSettings.tsx`: the page
//! shell with RevenueCat's tab rail, the General tab (name, ID, transfer behaviour, sandbox access,
//! transfer ownership, delete) and the route `/projects/:id/settings/:tab`. The Brand and Blocked
//! customers tabs live in their own modules; the other tab entries are rendered but their pages are
//! not ported yet (see the README).

use leptos::prelude::*;
use leptos_router::hooks::{use_navigate, use_params_map};
use leptos_router::NavigateOptions;
use wasm_bindgen_futures::{spawn_local, JsFuture};

use crate::api::{self, Me};
use crate::components::icons::Icon;
use crate::components::ui::{Dialog, Field};
use crate::pages::settings_ai::AiFeaturesTab;
use crate::pages::settings_audit::AuditLogsTab;
use crate::pages::settings_benchmarks::BenchmarksTab;
use crate::pages::settings_blocked::BlockedCustomersTab;
use crate::pages::settings_brand::BrandTab;
use crate::pages::settings_collaborators::CollaboratorsTab;
use crate::pages::settings_domains::DomainsTab;
use crate::pages::settings_export::ExportMoveTab;
use crate::pages::settings_lib::{self, Collaborator, Project};
use crate::pages::settings_ui::{SettingsTabs, Switch, TabDef};
use crate::pages::settings_verified::VerifiedMetricsTab;
use crate::pages::shell::Shell;
use crate::session::Session;

const BEHAVIORS: &[(&str, &str, &str)] = &[
    ("transfer", "Transfer to new App User ID", "The purchase moves to the app user ID that sent it last. The previous owner loses access. This is the usual choice and RevenueCat's default."),
    ("transfer_if_no_active", "Transfer if there are no active subscriptions", "The purchase moves only when the previous owner has no active subscription left. Otherwise the new app user ID is refused."),
    ("keep", "Keep with original App User ID", "The purchase stays with the first app user ID. Restoring on another account fails with \"receipt already in use\"."),
    ("share", "Share between App User IDs (legacy)", "Both app user IDs are merged into one customer and share access. Only for apps that relied on this older behaviour."),
];
const ACCESS: &[(&str, &str, &str)] = &[
    ("anybody", "Anybody", "Every sandbox and Test Store purchase unlocks entitlements and in-app currency. The default."),
    ("allowlist", "Allowlisted app user IDs", "Only the app user IDs below get anything from sandbox purchases. Purchases by anyone else are recorded but unlock nothing."),
    ("nobody", "Nobody", "Sandbox purchases are recorded and sent to webhooks but never unlock entitlements or in-app currency."),
];

const TABS: &[TabDef] = &[
    TabDef {
        value: "general",
        label: "General",
    },
    TabDef {
        value: "ai",
        label: "AI features",
    },
    TabDef {
        value: "benchmarks",
        label: "Benchmarks",
    },
    TabDef {
        value: "brand",
        label: "Brand",
    },
    TabDef {
        value: "audit-logs",
        label: "Audit logs",
    },
    TabDef {
        value: "blocked-customers",
        label: "Blocked customers",
    },
    TabDef {
        value: "collaborators",
        label: "Collaborators",
    },
    TabDef {
        value: "verified-metrics",
        label: "Verified Metrics",
    },
    TabDef {
        value: "domains",
        label: "Domains",
    },
    TabDef {
        value: "export",
        label: "Export and move",
    },
];

fn behavior_text(value: &str) -> &'static str {
    BEHAVIORS
        .iter()
        .find(|(id, _, _)| *id == value)
        .map(|(_, _, text)| *text)
        .unwrap_or("")
}

fn access_text(value: &str) -> &'static str {
    ACCESS
        .iter()
        .find(|(id, _, _)| *id == value)
        .map(|(_, _, text)| *text)
        .unwrap_or("")
}

#[component]
pub fn ProjectSettingsPage() -> impl IntoView {
    let params = use_params_map();
    view! {
        {move || {
            let project = params.read().get("id").unwrap_or_default();
            view! { <SettingsRoute project_id=project /> }
        }}
    }
}

#[component]
fn SettingsRoute(project_id: String) -> impl IntoView {
    let params = use_params_map();
    let session = expect_context::<Session>();
    let benchmarks = move || {
        session
            .me
            .get()
            .and_then(|me| me.account)
            .and_then(|account| account.features)
            .and_then(|features| features.benchmarks)
            .unwrap_or(false)
    };
    let visible_tabs = move || {
        TABS.iter()
            .copied()
            .filter(|tab| tab.value != "benchmarks" || benchmarks())
            .collect::<Vec<_>>()
    };
    let active = Signal::derive(move || {
        let raw = params.read().get("tab").unwrap_or_default();
        let known = TABS
            .iter()
            .any(|tab| tab.value == raw && (tab.value != "benchmarks" || benchmarks()));
        if known {
            raw
        } else {
            "general".to_string()
        }
    });
    let navigate = use_navigate();
    let project_for_tabs = project_id.clone();
    let change = Callback::new(move |tab: String| {
        navigate(
            &format!("/projects/{project_for_tabs}/settings/{tab}"),
            NavigateOptions::default(),
        );
    });
    let project_for_shell = project_id.clone();
    let project_for_panel = project_id.clone();
    view! {
        <Shell title="Project settings" project_id=project_for_shell>
            <div class="page narrow">
                <div class="head"><div><h1>"Project settings"</h1></div></div>
                {move || view! { <SettingsTabs active=active tabs=visible_tabs() on_change=change /> }}
                {move || {
                    let tab = active.get();
                    let panel = match tab.as_str() {
                        "general" => view! { <General project_id=project_for_panel.clone() /> }.into_any(),
                        "brand" => view! { <BrandTab project_id=project_for_panel.clone() /> }.into_any(),
                        "blocked-customers" => view! { <BlockedCustomersTab project_id=project_for_panel.clone() /> }.into_any(),
                        "audit-logs" => view! { <AuditLogsTab project_id=project_for_panel.clone() /> }.into_any(),
                        "collaborators" => view! { <CollaboratorsTab project_id=project_for_panel.clone() /> }.into_any(),
                        "verified-metrics" => view! { <VerifiedMetricsTab project_id=project_for_panel.clone() /> }.into_any(),
                        "domains" => view! { <DomainsTab project_id=project_for_panel.clone() /> }.into_any(),
                        "export" => view! { <ExportMoveTab project_id=project_for_panel.clone() /> }.into_any(),
                        "ai" => view! { <AiFeaturesTab project_id=project_for_panel.clone() /> }.into_any(),
                        "benchmarks" => view! { <BenchmarksTab project_id=project_for_panel.clone() /> }.into_any(),
                        _ => ().into_any(),
                    };
                    view! {
                        <div role="tabpanel" id=format!("settings-{tab}-panel") aria-labelledby=format!("settings-{tab}")>
                            {panel}
                        </div>
                    }
                }}
            </div>
        </Shell>
    }
}

#[component]
fn General(project_id: String) -> impl IntoView {
    let session = expect_context::<Session>();
    let project = RwSignal::new(None::<Project>);
    let error = RwSignal::new(None::<String>);
    let name = RwSignal::new(String::new());
    let behavior = RwSignal::new("transfer".to_string());
    let sandbox_on = RwSignal::new(false);
    let sandbox = RwSignal::new("transfer".to_string());
    let access = RwSignal::new("anybody".to_string());
    let testers = RwSignal::new(String::new());
    let form_error = RwSignal::new(None::<String>);
    let saving = RwSignal::new(false);
    let deleting = RwSignal::new(false);
    let transferring = RwSignal::new(false);
    let copied = RwSignal::new(false);

    let project_for_load = project_id.clone();
    Effect::new(move |_| {
        let path = project_for_load.clone();
        spawn_local(async move {
            match settings_lib::project(&path).await {
                Ok(answer) => apply_project(
                    answer, project, name, behavior, sandbox_on, sandbox, access, testers,
                ),
                Err(failure) => error.set(Some(failure.message)),
            }
        });
    });

    let tester_list = move || {
        let mut list = Vec::new();
        for line in testers.get().split(['\r', '\n']) {
            let line = line.trim();
            if !line.is_empty() && !list.iter().any(|entry: &String| entry == line) {
                list.push(line.to_string());
            }
        }
        list
    };
    let sandbox_value = move || sandbox_on.get().then(|| sandbox.get());
    let dirty = move || {
        let Some(p) = project.get() else { return false };
        name.get().trim() != p.name
            || behavior.get() != p.transfer_behavior
            || sandbox_value() != p.sandbox_transfer_behavior
            || access.get() != p.sandbox_testing_access
            || tester_list().join("\n") != p.sandbox_testers.join("\n")
    };
    let reset = move || {
        if let Some(p) = project.get_untracked() {
            name.set(p.name.clone());
            behavior.set(p.transfer_behavior.clone());
            sandbox_on.set(p.sandbox_transfer_behavior.is_some());
            sandbox.set(
                p.sandbox_transfer_behavior
                    .clone()
                    .unwrap_or_else(|| p.transfer_behavior.clone()),
            );
            access.set(p.sandbox_testing_access.clone());
            testers.set(p.sandbox_testers.join("\n"));
            form_error.set(None);
        }
    };

    let project_for_save = project_id.clone();
    let save = Callback::new(move |()| {
        if !name.get_untracked().trim().is_empty() && saving.get_untracked() {
            return;
        }
        if name.get_untracked().trim().is_empty() {
            form_error.set(Some("The project needs a name.".to_string()));
            return;
        }
        if access.get_untracked() == "allowlist"
            && tester_list().iter().any(|tester| tester.len() > 100)
        {
            form_error.set(Some("App user IDs are at most 100 characters.".to_string()));
            return;
        }
        saving.set(true);
        let body = serde_json::json!({
            "name": name.get_untracked().trim(),
            "transfer_behavior": behavior.get_untracked(),
            "sandbox_transfer_behavior": sandbox_value(),
            "sandbox_testing_access": access.get_untracked(),
            "sandbox_testers": tester_list(),
        });
        let path = project_for_save.clone();
        spawn_local(async move {
            match settings_lib::save_project(&path, &body).await {
                Ok(answer) => {
                    apply_project(
                        answer.clone(),
                        project,
                        name,
                        behavior,
                        sandbox_on,
                        sandbox,
                        access,
                        testers,
                    );
                    form_error.set(None);
                    refresh_session_project(session, &path, &answer.name);
                }
                Err(failure) => form_error.set(Some(failure.message)),
            }
            saving.set(false);
        });
    });

    let project_for_copy = project_id.clone();
    let copy = Callback::new(move |()| {
        let value = project_for_copy.clone();
        if let Some(window) = web_sys::window() {
            let promise = window.navigator().clipboard().write_text(&value);
            spawn_local(async move {
                if JsFuture::from(promise).await.is_ok() {
                    copied.set(true);
                }
            });
        }
    });

    let is_owner = move || {
        let Some(p) = project.get() else { return false };
        let Some(me) = session.me.get() else {
            return false;
        };
        match &p.owner {
            Some(owner) => owner.id == me.user.id,
            None => me
                .projects
                .iter()
                .any(|project| project.id == p.id && project.role == "admin"),
        }
    };

    view! {
        {move || match (error.get(), project.get()) {
            (Some(message), _) => view! {
                <div class="banner err" role="alert">"The project could not be loaded: "{message}</div>
            }.into_any(),
            (None, None) => view! { <div class="panel pb subtle">"Loading…"</div> }.into_any(),
            (None, Some(p)) => {
                let pid_for_delete = project_id.clone();
                let pid_for_transfer = project_id.clone();
                let pid_display = p.id.clone();
                let project_for_delete_row = p.clone();
                let project_for_transfer_row = p.clone();
                view! {
                <div class="stack">
                    <section class="panel">
                        <div class="ph"><b>"General settings"</b></div>
                        <div class="pb stack">
                            <div class="field">
                                <label for="project-name">"Project name"</label>
                                <input
                                    id="project-name"
                                    class="input"
                                    maxlength="100"
                                    aria-invalid=move || form_error.get().map(|_| "true").unwrap_or("false")
                                    prop:value=move || name.get()
                                    on:input=move |event| {
                                        name.set(event_target_value(&event));
                                        form_error.set(None);
                                    }
                                />
                                <span class="hint">"Used to identify the project in the dashboard."</span>
                                {move || form_error.get().map(|message| view! {
                                    <span class="err" role="alert">{message}</span>
                                })}
                            </div>
                            <Field label="Project ID" html_for="project-id" hint="Used in REST API v2 paths: /v2/projects/{project_id}/…">
                                <div class="copyfield" id="project-id">
                                    <code>{pid_display.clone()}</code>
                                    <button type="button" class="ib" aria-label="Copy project ID" title="Copy project ID" on:click=move |_| copy.run(())>
                                        {move || if copied.get() {
                                            view! { <Icon name="check" /> }.into_any()
                                        } else {
                                            view! { <Icon name="copy" /> }.into_any()
                                        }}
                                    </button>
                                </div>
                            </Field>
                        </div>
                    </section>
                    <section class="panel">
                        <div class="ph"><b>"Handling multiple app user IDs"</b></div>
                        <div class="pb stack">
                            <p class="section-sub">"What happens when a purchase that belongs to one signed-in app user ID is restored or posted again by a different one. This happens when someone restores purchases while signed in to a new account, or a lapsed customer subscribes again under a new ID."</p>
                            <div class="field">
                                <label for="behavior">"Transferring purchases seen on multiple app user IDs"</label>
                                <select id="behavior" class="select" prop:value=move || behavior.get() on:change=move |event| behavior.set(event_target_value(&event))>
                                    {BEHAVIORS.iter().map(|(value, label, _)| view! { <option value=*value>{*label}</option> }).collect_view()}
                                </select>
                                <span class="hint">{move || behavior_text(&behavior.get())}</span>
                            </div>
                            <Switch checked=Signal::derive(move || sandbox_on.get()) label="Use a different behavior for sandbox".to_string() on_click=Callback::new(move |on| {
                                sandbox_on.set(on);
                                if on { sandbox.set(behavior.get_untracked()); }
                            }) />
                            {move || sandbox_on.get().then(|| view! {
                                <div class="field">
                                    <label for="sandbox-behavior">"Sandbox behavior"</label>
                                    <select id="sandbox-behavior" class="select" prop:value=move || sandbox.get() on:change=move |event| sandbox.set(event_target_value(&event))>
                                        {BEHAVIORS.iter().map(|(value, label, _)| view! { <option value=*value>{*label}</option> }).collect_view()}
                                    </select>
                                    <span class="hint">{move || format!("Applies to sandbox and Test Store purchases. {}", behavior_text(&sandbox.get()))}</span>
                                </div>
                            })}
                        </div>
                    </section>
                    <section class="panel">
                        <div class="ph"><b>"Sandbox testing access"</b></div>
                        <div class="pb stack">
                            <p class="section-sub">"Who can receive entitlements and in-app currency from sandbox purchases, including Test Store purchases. Production purchases are never affected."</p>
                            <div class="field">
                                <label for="sandbox-access">"Allow testing entitlements and in-app currency for"</label>
                                <select id="sandbox-access" class="select" prop:value=move || access.get() on:change=move |event| access.set(event_target_value(&event))>
                                    {ACCESS.iter().map(|(value, label, _)| view! { <option value=*value>{*label}</option> }).collect_view()}
                                </select>
                                <span class="hint">{move || access_text(&access.get())}</span>
                            </div>
                            {move || (access.get() == "allowlist").then(|| view! {
                                <div class="field">
                                    <label for="sandbox-testers">"Allowlisted app user IDs"</label>
                                    <textarea id="sandbox-testers" class="textarea" rows="5" spellcheck="false" placeholder="qa_tester_1\n$RCAnonymousID:…" prop:value=move || testers.get() on:input=move |event| testers.set(event_target_value(&event))></textarea>
                                    <span class="hint">{move || format!("One per line, up to 500. Any alias of a customer counts. {} listed.", tester_list().len())}</span>
                                </div>
                            })}
                        </div>
                    </section>
                    <section class="panel">
                        <div class="ph"><b>"Transfer project ownership"</b></div>
                        <div class="pb hrow between">
                            <p class="section-sub">
                                "Hand the project to a collaborator with the Admin role. "
                                {match &p.owner {
                                    Some(owner) => view! { <>"The owner is "<b>{owner.label()}</b>"."</> }.into_any(),
                                    None => view! { "The project has no owner on record, so any admin can transfer it." }.into_any(),
                                }}
                                " You stay an admin."
                            </p>
                            <button
                                type="button"
                                class="btn btn-line"
                                disabled=move || !is_owner()
                                title=move || if is_owner() { String::new() } else { "Only the project owner can transfer ownership".to_string() }
                                on:click=move |_| transferring.set(true)
                            >"Transfer ownership"</button>
                        </div>
                    </section>
                    <section class="panel danger">
                        <div class="ph"><b>"Delete project"</b></div>
                        <div class="pb hrow between">
                            <p class="section-sub">"Removes the project, its apps, customers and all data for every collaborator. This cannot be undone."</p>
                            <button type="button" class="btn btn-danger" on:click=move |_| deleting.set(true)><Icon name="trash" />"Delete project"</button>
                        </div>
                    </section>
                    {move || dirty().then(|| view! {
                        <div class="unsaved" role="region" aria-label="Unsaved changes">
                            <span>"You have unsaved changes."</span>
                            <div class="actions">
                                <button type="button" class="btn btn-line" disabled=move || saving.get() on:click=move |_| reset()>"Discard"</button>
                                <button type="button" class="btn btn-dark" disabled=move || saving.get() on:click=move |_| save.run(())>{move || if saving.get() { "Saving…" } else { "Save changes" }}</button>
                            </div>
                        </div>
                    })}
                    {move || deleting.get().then(|| view! {
                        <DeleteProject project_id=pid_for_delete.clone() project=project_for_delete_row.clone() on_close=Callback::new(move |_| deleting.set(false)) />
                    })}
                    {move || transferring.get().then(|| view! {
                        <TransferOwnership project_id=pid_for_transfer.clone() project=project_for_transfer_row.clone() on_close=Callback::new(move |_| transferring.set(false)) />
                    })}
                </div>
                }.into_any()
            },
        }}
    }
}

#[allow(clippy::too_many_arguments)]
fn apply_project(
    p: Project,
    project: RwSignal<Option<Project>>,
    name: RwSignal<String>,
    behavior: RwSignal<String>,
    sandbox_on: RwSignal<bool>,
    sandbox: RwSignal<String>,
    access: RwSignal<String>,
    testers: RwSignal<String>,
) {
    name.set(p.name.clone());
    behavior.set(p.transfer_behavior.clone());
    sandbox_on.set(p.sandbox_transfer_behavior.is_some());
    sandbox.set(
        p.sandbox_transfer_behavior
            .clone()
            .unwrap_or_else(|| p.transfer_behavior.clone()),
    );
    access.set(p.sandbox_testing_access.clone());
    testers.set(p.sandbox_testers.join("\n"));
    project.set(Some(p));
}

fn refresh_session_project(session: Session, project_id: &str, name: &str) {
    if let Some(mut me) = session.me.get_untracked() {
        if let Some(project) = me
            .projects
            .iter_mut()
            .find(|project| project.id == project_id)
        {
            project.name = name.to_string();
        }
        session.set_me(me);
    }
}

#[component]
fn DeleteProject(project_id: String, project: Project, on_close: Callback<()>) -> impl IntoView {
    let session = expect_context::<Session>();
    let navigate = use_navigate();
    let typed = RwSignal::new(String::new());
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let expected = project.name.clone();
    let ok = Memo::new(move |_| typed.get().trim() == expected);
    let name = project.name.clone();
    let name_for_footer = project.name.clone();
    let project_for_delete = project_id.clone();
    let delete = move |_| {
        if !ok.get() {
            return;
        }
        busy.set(true);
        let path = project_for_delete.clone();
        let navigate = navigate.clone();
        spawn_local(async move {
            match settings_lib::delete_project(&path).await {
                Ok(_) => {
                    if let Ok(me) = api::get::<Me>("/auth/me").await {
                        session.set_me(me);
                    }
                    navigate("/", NavigateOptions::default());
                }
                Err(failure) => {
                    error.set(Some(failure.message));
                    busy.set(false);
                }
            }
        });
    };
    let footer = view! {
        <button type="button" class="btn btn-line" disabled=move || busy.get() on:click=move |_| on_close.run(())>"Cancel"</button>
        <button type="button" class="btn btn-danger" disabled=move || !ok.get() || busy.get() on:click=delete>
            {move || if busy.get() { "Deleting…" } else { "Delete project" }}
        </button>
    }.into_any();
    view! {
        <Dialog title=format!("Delete {name_for_footer}?") footer=footer on_close=Callback::new(move |_| {
            if !busy.get_untracked() { on_close.run(()); }
        })>
            <div class="confirm">
                <p>"This permanently deletes the project's apps, SDK keys, products, offerings, customers, purchase history, webhooks and API keys. Apps using its keys stop working at once."</p>
                <p>"This cannot be undone."</p>
            </div>
            <Field label=format!("Type {name} to confirm") html_for="confirm-name">
                <input id="confirm-name" class="input" autocomplete="off" autofocus prop:value=move || typed.get() on:input=move |event| typed.set(event_target_value(&event)) />
            </Field>
            {move || error.get().map(|message| view! { <div class="banner err" role="alert">{message}</div> })}
        </Dialog>
    }
}

#[component]
fn TransferOwnership(
    project_id: String,
    project: Project,
    on_close: Callback<()>,
) -> impl IntoView {
    let session = expect_context::<Session>();
    let people = RwSignal::new(None::<Vec<Collaborator>>);
    let selected = RwSignal::new(String::new());
    let typed = RwSignal::new(String::new());
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let project_for_load = project_id.clone();
    Effect::new(move |_| {
        let path = project_for_load.clone();
        spawn_local(async move {
            if let Ok(items) = settings_lib::collaborators(&path).await {
                people.set(Some(items));
            }
        });
    });
    let me_id = session.me.get().map(|me| me.user.id).unwrap_or_default();
    let me_id_for_admins = me_id.clone();
    let admins = move || {
        people
            .get()
            .unwrap_or_default()
            .into_iter()
            .filter(|person| person.role == "admin" && person.id != me_id_for_admins)
            .collect::<Vec<_>>()
    };
    let expected = project.name.clone();
    let ok = Memo::new(move |_| {
        let selected_id = selected.get();
        let has_target =
            people.get().unwrap_or_default().iter().any(|person| {
                person.role == "admin" && person.id != me_id && person.id == selected_id
            });
        has_target && typed.get().trim() == expected
    });
    let name_for_footer = project.name.clone();
    let project_for_post = project_id.clone();
    let send = move |_| {
        if !ok.get() {
            return;
        }
        busy.set(true);
        let path = project_for_post.clone();
        let user_id = selected.get_untracked();
        spawn_local(async move {
            match settings_lib::transfer_ownership(&path, &user_id).await {
                Ok(_) => on_close.run(()),
                Err(failure) => {
                    error.set(Some(failure.message));
                    busy.set(false);
                }
            }
        });
    };
    let footer = view! {
        <button type="button" class="btn btn-line" disabled=move || busy.get() on:click=move |_| on_close.run(())>"Cancel"</button>
        <button type="button" class="btn btn-dark" disabled=move || !ok.get() || busy.get() on:click=send>
            {move || if busy.get() { "Transferring…" } else { "Transfer ownership" }}
        </button>
    }.into_any();
    view! {
        <Dialog title="Transfer project ownership" footer=footer on_close=Callback::new(move |_| {
            if !busy.get_untracked() { on_close.run(()); }
        })>
            <div class="stack">
                <p class="section-sub">"The new owner must already be an Admin collaborator. You stay an admin, but only the new owner can transfer the project again."</p>
                {move || match people.get() {
                    None => view! { <div class="subtle">"Loading collaborators…"</div> }.into_any(),
                    Some(_) if admins().is_empty() => view! {
                        <div class="banner warn" role="status">"No other collaborator is an Admin. Invite someone or change a role on the Collaborators tab first."</div>
                    }.into_any(),
                    Some(_) => {
                        let admins_now = admins();
                        view! {
                            <Field label="New owner" html_for="new-owner">
                                <select id="new-owner" class="select" prop:value=move || selected.get() on:change=move |event| selected.set(event_target_value(&event))>
                                    <option value="">"Choose an admin…"</option>
                                    {admins_now.into_iter().map(|person| {
                                        let label = match &person.name {
                                            Some(name) if !name.is_empty() => format!("{name} ({})", person.email),
                                            _ => person.email.clone(),
                                        };
                                        view! { <option value=person.id.clone()>{label}</option> }
                                    }).collect_view()}
                                </select>
                            </Field>
                        }.into_any()
                    },
                }}
                <Field label=format!("Type {name_for_footer} to confirm") html_for="transfer-confirm">
                    <input id="transfer-confirm" class="input" autocomplete="off" prop:value=move || typed.get() on:input=move |event| typed.set(event_target_value(&event)) />
                </Field>
                {move || error.get().map(|message| view! { <div class="banner err" role="alert">{message}</div> })}
            </div>
        </Dialog>
    }
}
