//! Collaborators tab, ported from `Collaborators` in `apps/dashboard/src/pages/setup/ProjectSettings.tsx`:
//! members and their roles (`GET/POST/DELETE …/collaborators`), pending invites (`GET …/invites`,
//! resend and revoke), the invite dialog (`POST …/invites`) and the role descriptions.

use leptos::prelude::*;
use leptos_router::hooks::use_navigate;
use leptos_router::NavigateOptions;
use wasm_bindgen_futures::spawn_local;

use crate::api;
use crate::components::icons::Icon;
use crate::components::ui::{Dialog, Menu, MenuItem, Tag};
use crate::fmt;
use crate::pages::catalog::Page;
use crate::pages::settings_lib::base;
use crate::pages::settings_ui::ConfirmDialog;
use crate::session::Session;

#[derive(Clone, Debug, Default, serde::Deserialize)]
struct Collaborator {
    #[serde(default)]
    id: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    email: String,
    #[serde(default)]
    role: String,
    #[serde(default)]
    accepted_at: Option<f64>,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
struct Invite {
    #[serde(default)]
    id: String,
    #[serde(default)]
    email: String,
    #[serde(default)]
    role: String,
    #[serde(default)]
    status: String,
    #[serde(default)]
    last_sent_at: f64,
}

const ROLES: &[(&str, &str, &str)] = &[
    ("admin", "Admin", "Everything, including inviting and removing people, secret API keys and deleting the project."),
    ("developer", "Developer", "Apps, catalog, customers and integrations. Cannot create secret API keys or manage members."),
    ("viewer", "Viewer", "Sees everything, changes nothing."),
];

fn role_of(role: &str) -> &'static str {
    match role {
        "read_only" | "viewer" => "viewer",
        "developer" => "developer",
        _ => "admin",
    }
}

fn role_label(role: &str) -> &'static str {
    if ["admin", "developer", "viewer", "read_only"].contains(&role) {
        ROLES
            .iter()
            .find(|(value, _, _)| *value == role_of(role))
            .map(|(_, label, _)| *label)
            .unwrap_or("Admin")
    } else {
        "Custom role"
    }
}

#[component]
pub fn CollaboratorsTab(project_id: String) -> impl IntoView {
    let session = expect_context::<Session>();
    let navigate = use_navigate();
    let people = RwSignal::new(None::<Vec<Collaborator>>);
    let invites = RwSignal::new(None::<Vec<Invite>>);
    let error = RwSignal::new(None::<String>);
    let reload = RwSignal::new(0_u32);
    let inviting = RwSignal::new(false);
    let confirm = RwSignal::new(None::<ConfirmState>);

    let project_for_admin = project_id.clone();
    let is_admin = Memo::new(move |_| {
        session
            .me
            .get()
            .and_then(|me| {
                me.projects
                    .into_iter()
                    .find(|project| project.id == project_for_admin)
                    .map(|project| project.role == "admin")
            })
            .unwrap_or(false)
    });
    let verify_first = move || {
        session
            .me
            .get()
            .and_then(|me| me.account)
            .map(|account| account.email_verification_required)
            .unwrap_or(false)
    };
    let my_id = move || session.me.get().map(|me| me.user.id).unwrap_or_default();

    let project_for_load = project_id.clone();
    Effect::new(move |_| {
        let _ = reload.get();
        let path = project_for_load.clone();
        spawn_local(async move {
            match api::get::<Page<Collaborator>>(&format!("{}/collaborators", base(&path))).await {
                Ok(page) => people.set(Some(page.items)),
                Err(failure) => error.set(Some(failure.message)),
            }
            if let Ok(page) = api::get::<Page<Invite>>(&format!("{}/invites", base(&path))).await {
                invites.set(Some(page.items));
            }
        });
    });

    let project_for_role = project_id.clone();
    let set_role = Callback::new(move |(collaborator, role): (Collaborator, String)| {
        let path = project_for_role.clone();
        let id = collaborator.id.clone();
        let self_change = id == my_id();
        let session = session;
        spawn_local(async move {
            if api::post::<serde_json::Value, _>(
                &format!(
                    "{}/collaborators/{}",
                    base(&path),
                    crate::fmt::encode_uri_component(&id)
                ),
                &serde_json::json!({ "role": role }),
            )
            .await
            .is_ok()
            {
                if self_change {
                    if let Ok(me) = api::get::<crate::api::Me>("/auth/me").await {
                        session.set_me(me);
                    }
                }
                reload.update(|value| *value += 1);
            }
        });
    });

    let project_for_remove = project_id.clone();
    let confirm_signal = confirm;
    let remove = Callback::new(move |collaborator: Collaborator| {
        let self_remove = collaborator.id == my_id();
        let label = if self_remove {
            "Leave project".to_string()
        } else {
            "Remove".to_string()
        };
        let title = if self_remove {
            "Leave this project?".to_string()
        } else {
            format!(
                "Remove {}?",
                collaborator
                    .name
                    .clone()
                    .filter(|name| !name.is_empty())
                    .unwrap_or_else(|| collaborator.email.clone())
            )
        };
        let body = if self_remove {
            "You lose access to this project at once. An admin can invite you again.".to_string()
        } else {
            format!(
                "{} loses access to this project at once. You can invite them again later.",
                collaborator.email
            )
        };
        let id = collaborator.id.clone();
        let path = project_for_remove.clone();
        let navigate = navigate.clone();
        confirm_signal.set(Some(ConfirmState {
            title,
            body,
            label,
            run: Callback::new(move |()| {
                let path = path.clone();
                let id = id.clone();
                let navigate = navigate.clone();
                spawn_local(async move {
                    if api::delete::<serde_json::Value>(&format!(
                        "{}/collaborators/{}",
                        base(&path),
                        crate::fmt::encode_uri_component(&id)
                    ))
                    .await
                    .is_ok()
                    {
                        if self_remove {
                            if let Ok(me) = api::get::<crate::api::Me>("/auth/me").await {
                                session.set_me(me);
                            }
                            navigate("/", NavigateOptions::default());
                        } else {
                            reload.update(|value| *value += 1);
                        }
                    }
                });
            }),
        }));
    });

    let project_for_invite = project_id.clone();
    let project_for_resend = project_id.clone();
    let resend = Callback::new(move |invite: Invite| {
        let path = project_for_resend.clone();
        spawn_local(async move {
            let _ = api::post_empty::<serde_json::Value>(&format!(
                "{}/invites/{}/actions/resend",
                base(&path),
                crate::fmt::encode_uri_component(&invite.id)
            ))
            .await;
            reload.update(|value| *value += 1);
        });
    });
    let project_for_revoke = project_id.clone();
    let confirm_for_revoke = confirm;
    let revoke = Callback::new(move |invite: Invite| {
        let path = project_for_revoke.clone();
        let id = invite.id.clone();
        confirm_for_revoke.set(Some(ConfirmState {
            title: format!("Revoke the invite for {}?", invite.email),
            body: "The link in their email stops working. You can invite them again later."
                .to_string(),
            label: "Revoke invite".to_string(),
            run: Callback::new(move |()| {
                let path = path.clone();
                let id = id.clone();
                spawn_local(async move {
                    let _ = api::delete::<serde_json::Value>(&format!(
                        "{}/invites/{}",
                        base(&path),
                        crate::fmt::encode_uri_component(&id)
                    ))
                    .await;
                    reload.update(|value| *value += 1);
                });
            }),
        }));
    });

    view! {
        <div class="stack">
            <section class="panel">
                <div class="ph">
                    <b>"Members"</b>
                    <button
                        type="button"
                        class="btn btn-dark"
                        disabled=move || !is_admin.get() || verify_first()
                        title=move || if !is_admin.get() { "Only admins can invite people".to_string() } else if verify_first() { "Confirm your email address first".to_string() } else { String::new() }
                        on:click=move |_| inviting.set(true)
                    ><Icon name="userplus" />"Invite"</button>
                </div>
                {move || error.get().map(|message| view! {
                    <div class="pb"><div class="banner err" role="alert">{message}</div></div>
                })}
                {move || people.get().is_none().then(|| view! { <div class="pb subtle">"Loading…"</div> })}
                {move || people.get().map(|list| {
                    let admin = is_admin.get();
                    let me = my_id();
                    let rows = list.into_iter().map(|person| {
                        let self_now = person.id == me;
                        let name = person.name.clone().filter(|name| !name.is_empty()).unwrap_or_else(|| person.email.clone());
                        let role = person.role.clone();
                        let for_remove = person.clone();
                        let role_select = if admin && ["admin", "developer", "viewer", "read_only"].contains(&role.as_str()) {
                            let collaborator = person.clone();
                            let role_value = role_of(&role).to_string();
                            view! {
                                <select class="select" aria-label=format!("Role of {}", person.email) prop:value=role_value on:change=move |event| set_role.run((collaborator.clone(), event_target_value(&event)))>
                                    {ROLES.iter().map(|(value, label, _)| view! { <option value=*value>{*label}</option> }).collect_view()}
                                </select>
                            }.into_any()
                        } else {
                            let tone = if role_of(&role) == "admin" { "gold" } else { "muted" };
                            let text = role_label(&role);
                            view! { <Tag tone=tone>{text}</Tag> }.into_any()
                        };
                        let label = format!("Actions for {}", person.email);
                        let actions = (admin || self_now).then(|| view! {
                            <Menu label=label items=vec![
                                MenuItem { danger: true, ..MenuItem::action(if self_now { "Leave project" } else { "Remove from project" }, "trash", Callback::new(move |_| remove.run(for_remove.clone()))) },
                            ] />
                        });
                        view! {
                            <tr>
                                <td><b>{name}</b>{self_now.then(|| view! { <span class="subtle">" (you)"</span> })}</td>
                                <td class="hide-sm">{person.email.clone()}</td>
                                <td>{role_select}</td>
                                <td class="hide-sm">{person.accepted_at.map(fmt::date).unwrap_or_default()}</td>
                                <td class="actions-cell">{actions}</td>
                            </tr>
                        }
                    }).collect_view();
                    view! {
                        <div class="tbl members">
                            <table>
                                <thead><tr><th>"Name"</th><th class="hide-sm">"Email"</th><th>"Role"</th><th class="hide-sm">"Joined"</th><th aria-label="Actions" /></tr></thead>
                                <tbody>{rows}</tbody>
                            </table>
                        </div>
                    }
                })}
            </section>
            {move || invites.get().filter(|list| !list.is_empty()).map(|list| {
                let admin = is_admin.get();
                let rows = list.into_iter().map(|invite| {
                    let label = format!("Actions for the invite to {}", invite.email);
                    let for_resend = invite.clone();
                    let for_revoke = invite.clone();
                    view! {
                        <tr>
                            <td><b>{invite.email.clone()}</b>{invite.status.as_str().eq("expired").then(|| view! { <span class="show-sm">" "<Tag tone="down">"Expired"</Tag></span> })}</td>
                            <td>{role_label(&invite.role)}</td>
                            <td class="hide-sm"><Tag tone=if invite.status == "expired" { "down" } else { "info" }>{if invite.status == "expired" { "Expired" } else { "Pending" }}</Tag></td>
                            <td class="hide-sm">{fmt::date(invite.last_sent_at)}</td>
                            <td class="actions-cell">{admin.then(|| view! {
                                <Menu label=label items=vec![
                                    MenuItem::action("Resend invite", "refresh", Callback::new(move |_| resend.run(for_resend.clone()))),
                                    MenuItem { danger: true, ..MenuItem::action("Revoke invite", "trash", Callback::new(move |_| revoke.run(for_revoke.clone()))) },
                                ] />
                            })}</td>
                        </tr>
                    }
                }).collect_view();
                view! {
                    <section class="panel">
                        <div class="ph"><b>"Pending invites"</b></div>
                        <div class="tbl members">
                            <table>
                                <thead><tr><th>"Email"</th><th>"Role"</th><th class="hide-sm">"Status"</th><th class="hide-sm">"Sent"</th><th aria-label="Actions" /></tr></thead>
                                <tbody>{rows}</tbody>
                            </table>
                        </div>
                    </section>
                }
            })}
            <section class="panel">
                <div class="ph"><b>"Roles"</b></div>
                <div class="pb stack">
                    {ROLES.iter().map(|(_, label, text)| view! {
                        <p class="section-sub"><b>{format!("{label}.")}</b>" "{*text}</p>
                    }).collect_view()}
                    {move || (!is_admin.get()).then(|| view! { <p class="section-sub">"Only admins can invite people and change roles."</p> })}
                    {move || (is_admin.get() && verify_first()).then(|| view! { <p class="section-sub">"Confirm your email address (see the banner at the top) to invite people."</p> })}
                </div>
            </section>
            {move || inviting.get().then(|| view! {
                <InviteDialog project_id=project_for_invite.clone() on_done=Callback::new(move |_| { inviting.set(false); reload.update(|value| *value += 1); }) />
            })}
            {move || confirm.get().map(|state| view! {
                <ConfirmDialog title=state.title confirm_label=state.label danger=true on_confirm=state.run on_close=Callback::new(move |_| confirm.set(None))>
                    {state.body}
                </ConfirmDialog>
            })}
        </div>
    }
}

#[derive(Clone)]
struct ConfirmState {
    title: String,
    body: String,
    label: String,
    run: Callback<()>,
}

#[component]
fn InviteDialog(project_id: String, on_done: Callback<()>) -> impl IntoView {
    let email = RwSignal::new(String::new());
    let role = RwSignal::new("developer".to_string());
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let send = {
        let path = project_id.clone();
        move |_| {
            let value = email.get_untracked().trim().to_string();
            if !value.contains('@')
                || !value
                    .split('@')
                    .nth(1)
                    .map(|domain| domain.contains('.'))
                    .unwrap_or(false)
            {
                error.set(Some("Enter a valid email address.".to_string()));
                return;
            }
            busy.set(true);
            error.set(None);
            let path = path.clone();
            let role = role.get_untracked();
            spawn_local(async move {
                match api::post::<serde_json::Value, _>(
                    &format!("{}/invites", base(&path)),
                    &serde_json::json!({ "email": value, "role": role }),
                )
                .await
                {
                    Ok(_) => on_done.run(()),
                    Err(failure) => {
                        error.set(Some(failure.message));
                        busy.set(false);
                    }
                }
            });
        }
    };
    let footer = view! {
        <button type="button" class="btn btn-line" disabled=move || busy.get() on:click=move |_| on_done.run(())>"Cancel"</button>
        <button type="button" class="btn btn-dark" disabled=move || busy.get() on:click=send>{move || if busy.get() { "Sending…" } else { "Send invite" }}</button>
    }.into_any();
    view! {
        <Dialog title="Invite to this project" footer=footer on_close=Callback::new(move |_| { if !busy.get_untracked() { on_done.run(()); } })>
            <div class="stack">
                <div class="field">
                    <label for="invite-email">"Email"</label>
                    <input id="invite-email" class="input" type="email" autocomplete="off" prop:value=move || email.get() on:input=move |event| { email.set(event_target_value(&event)); error.set(None); } />
                    <span class="hint">"They get a link that works for 7 days. People without an account create one from it."</span>
                </div>
                <div class="field">
                    <label for="invite-role">"Role"</label>
                    <select id="invite-role" class="select" prop:value=move || role.get() on:change=move |event| role.set(event_target_value(&event))>
                        {ROLES.iter().map(|(value, label, _)| view! { <option value=*value>{*label}</option> }).collect_view()}
                    </select>
                    <span class="hint">{move || ROLES.iter().find(|(value, _, _)| *value == role.get()).map(|(_, _, text)| *text).unwrap_or("")}</span>
                </div>
                {move || error.get().map(|message| view! { <div class="banner err" role="alert">{message}</div> })}
            </div>
        </Dialog>
    }
}
