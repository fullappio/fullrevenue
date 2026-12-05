//! API keys, ported from `apps/dashboard/src/pages/setup/ApiKeys.tsx`: the public keys of every
//! app, the secret keys for API v2 with their permissions, creation (the key is shown once) and
//! revocation, plus the loading, error and empty states.

use std::collections::HashMap;

use leptos::prelude::*;
use leptos_router::hooks::use_params_map;
use wasm_bindgen_futures::spawn_local;

use crate::api;
use crate::components::icons::Icon;
use crate::components::ui::{Menu, MenuItem, PageHead, Tag};
use crate::fmt;
use crate::pages::apps::{KeyCell, StoreCell};
use crate::pages::settings_bits::CodeBlock;
use crate::pages::settings_ui::ConfirmDialog;
use crate::pages::setup_lib::{self, permission_summary, App, SecretKey};
use crate::pages::shell::Shell;

#[component]
pub fn ApiKeysPage() -> impl IntoView {
    let params = use_params_map();
    view! {
        {move || {
            let id = params.read().get("id").unwrap_or_default();
            view! { <ApiKeys project_id=id /> }
        }}
    }
}

#[component]
fn ApiKeys(project_id: String) -> impl IntoView {
    let apps = RwSignal::new(None::<Vec<App>>);
    let apps_error = RwSignal::new(None::<String>);
    let keys = RwSignal::new(None::<Vec<SecretKey>>);
    let keys_error = RwSignal::new(None::<String>);
    let keys_reload = RwSignal::new(0_u32);
    let creating = RwSignal::new(false);
    let created = RwSignal::new(None::<SecretKey>);
    let revoking = RwSignal::new(None::<SecretKey>);

    let project_for_apps = project_id.clone();
    Effect::new(move |_| {
        let project = project_for_apps.clone();
        spawn_local(async move {
            match setup_lib::apps(&project).await {
                Ok(items) => apps.set(Some(items)),
                Err(failure) => apps_error.set(Some(failure.message)),
            }
        });
    });
    let project_for_keys = project_id.clone();
    Effect::new(move |_| {
        let _ = keys_reload.get();
        let project = project_for_keys.clone();
        keys.set(None);
        keys_error.set(None);
        spawn_local(async move {
            match setup_lib::secret_keys(&project).await {
                Ok(items) => keys.set(Some(items)),
                Err(failure) => keys_error.set(Some(failure.message)),
            }
        });
    });

    let project_for_shell = project_id.clone();
    let project_for_shell_view = project_for_shell.clone();
    let project_for_manage = project_id.clone();
    let project_for_public = project_id.clone();
    let project_for_dialog = project_id.clone();
    let project_for_revoke = project_id.clone();

    view! {
        <Shell title="API keys" project_id=project_for_shell_view>
            <div class="page">
                <PageHead
                    title="API keys"
                    sub="Public keys go in your app. Secret keys are for your server and the REST API: keep them out of apps and source control."
                />
                <section class="panel">
                    <div class="ph">
                        <b>"Public app-specific keys"</b>
                        <a class="link" href=format!("/projects/{project_for_manage}/apps")>"Manage apps →"</a>
                    </div>
                    {move || {
                        if apps.get().is_none() && apps_error.get().is_none() {
                            return view! { <div class="pb subtle">"Loading…"</div> }.into_any();
                        }
                        if let Some(message) = apps_error.get() {
                            return view! { <div class="pb"><div class="banner err" role="alert">"The apps could not be loaded: "{message}</div></div> }.into_any();
                        }
                        let items = apps.get().unwrap_or_default();
                        if items.is_empty() {
                            return view! {
                                <div class="pb section-sub">
                                    "No apps yet. "<a class="linkish" href=format!("/projects/{project_for_public}/apps?add=app_store")>"Add an app"</a>" to get its public key."
                                </div>
                            }.into_any();
                        }
                        view! {
                            <div class="tbl">
                                <table>
                                    <thead><tr><th>"App"</th><th>"Public key"</th><th>"Environment"</th></tr></thead>
                                    <tbody>
                                        {items.into_iter().map(|app| {
                                            let sandbox = app.kind == "test_store";
                                            view! {
                                                <tr>
                                                    <td><StoreCell name=app.name.clone() kind=app.kind.clone() /></td>
                                                    <td><KeyCell project_id=project_for_public.clone() app_id=app.id.clone() /></td>
                                                    <td><Tag tone=if sandbox { "info" } else { "muted" }>{if sandbox { "Sandbox" } else { "Production" }}</Tag></td>
                                                </tr>
                                            }
                                        }).collect_view()}
                                    </tbody>
                                </table>
                            </div>
                        }.into_any()
                    }}
                </section>
                <section class="panel">
                    <div class="ph">
                        <b>"Secret keys"</b>
                        {move || keys.get().map(|items| (!items.is_empty()).then(|| view! {
                            <button type="button" class="btn btn-dark" on:click=move |_| creating.set(true)><Icon name="plus" />"New secret key"</button>
                        }))}
                    </div>
                    {move || {
                        if keys.get().is_none() && keys_error.get().is_none() {
                            return view! { <div class="pb subtle">"Loading…"</div> }.into_any();
                        }
                        if let Some(message) = keys_error.get() {
                            return view! { <div class="pb"><div class="banner err" role="alert">"The keys could not be loaded: "{message}</div></div> }.into_any();
                        }
                        let items = keys.get().unwrap_or_default();
                        if items.is_empty() {
                            return view! {
                                <div class="pb stack" style="align-items: flex-start">
                                    <p class="section-sub">"No secret keys yet. Create one to call the REST API (v2) from your server, for example to grant entitlements or read customers."</p>
                                    <button type="button" class="btn btn-dark" on:click=move |_| creating.set(true)><Icon name="plus" />"New secret key"</button>
                                </div>
                            }.into_any();
                        }
                        let now = js_sys::Date::now();
                        view! {
                            <div class="tbl">
                                <table>
                                    <thead><tr><th>"Name"</th><th>"Key"</th><th>"Permissions"</th><th>"Created"</th><th>"Last used"</th><th aria-label="Actions"></th></tr></thead>
                                    <tbody>
                                        {items.into_iter().map(|key| {
                                            let summary = permission_summary(&key.permissions);
                                            let title = key.permissions.join("\n");
                                            let last_used = key.last_used_at.map(|at| fmt::ago(at, now)).unwrap_or_else(|| "Never".to_string());
                                            let key_for_revoke = key.clone();
                                            let item = MenuItem { danger: true, ..MenuItem::action("Revoke key", "trash", Callback::new(move |_| revoking.set(Some(key_for_revoke.clone())))) };
                                            view! {
                                                <tr>
                                                    <td><b>{key.name.clone()}</b></td>
                                                    <td class="id">{key.prefix.clone()}"…"</td>
                                                    <td title=title>{summary}</td>
                                                    <td>{fmt::date(key.created_at)}</td>
                                                    <td class="muted">{last_used}</td>
                                                    <td class="amt"><Menu label=format!("Actions for {}", key.name) items=vec![item] /></td>
                                                </tr>
                                            }
                                        }).collect_view()}
                                    </tbody>
                                </table>
                            </div>
                        }.into_any()
                    }}
                </section>
            </div>
            {move || creating.get().then(|| view! {
                <CreateKeyDialog
                    project_id=project_for_dialog.clone()
                    on_close=Callback::new(move |_| creating.set(false))
                    on_created=Callback::new(move |key: SecretKey| {
                        creating.set(false);
                        created.set(Some(key));
                        keys_reload.update(|value| *value += 1);
                    })
                />
            })}
            {move || created.get().map(|key| view! {
                <ShowOnceDialog project_id=project_for_shell.clone() key=key.clone() on_close=Callback::new(move |_| created.set(None)) />
            })}
            {move || revoking.get().map(|key| {
                let name = key.name.clone();
                let prefix = key.prefix.clone();
                let id = key.id.clone();
                let project = project_for_revoke.clone();
                view! {
                    <ConfirmDialog
                        title=format!("Revoke {name}?")
                        confirm_label="Revoke key".to_string()
                        danger=true
                        on_confirm=Callback::new(move |_| {
                            let project = project.clone();
                            let id = id.clone();
                            spawn_local(async move {
                                let _ = api::delete::<serde_json::Value>(&format!(
                                    "/v2/projects/{}/api_keys/{}",
                                    project,
                                    crate::fmt::encode_uri_component(&id)
                                )).await;
                                keys_reload.update(|value| *value += 1);
                            });
                            revoking.set(None);
                        })
                        on_close=Callback::new(move |_| revoking.set(None))
                    >
                        <p>"Servers using "<span class="mono">{prefix}"…"</span>" get \"Invalid API key\" from the next request. This cannot be undone."</p>
                    </ConfirmDialog>
                }
            })}
        </Shell>
    }
}

struct Resource {
    id: &'static str,
    label: &'static str,
    read_only: bool,
}

struct Group {
    domain: &'static str,
    label: &'static str,
    resources: &'static [Resource],
}

const GROUPS: &[Group] = &[
    Group {
        domain: "project_configuration",
        label: "Project configuration",
        resources: &[
            Resource {
                id: "projects",
                label: "Projects",
                read_only: false,
            },
            Resource {
                id: "apps",
                label: "Apps",
                read_only: false,
            },
            Resource {
                id: "products",
                label: "Products",
                read_only: false,
            },
            Resource {
                id: "entitlements",
                label: "Entitlements",
                read_only: false,
            },
            Resource {
                id: "offerings",
                label: "Offerings",
                read_only: false,
            },
            Resource {
                id: "packages",
                label: "Packages",
                read_only: false,
            },
            Resource {
                id: "integrations",
                label: "Integrations (webhooks)",
                read_only: false,
            },
            Resource {
                id: "collaborators",
                label: "Collaborators",
                read_only: true,
            },
            Resource {
                id: "api_keys",
                label: "API keys",
                read_only: false,
            },
        ],
    },
    Group {
        domain: "customer_information",
        label: "Customer information",
        resources: &[
            Resource {
                id: "customers",
                label: "Customers",
                read_only: false,
            },
            Resource {
                id: "subscriptions",
                label: "Subscriptions",
                read_only: false,
            },
            Resource {
                id: "purchases",
                label: "Purchases",
                read_only: false,
            },
            Resource {
                id: "invoices",
                label: "Invoices",
                read_only: false,
            },
        ],
    },
    Group {
        domain: "charts_metrics",
        label: "Charts and metrics",
        resources: &[
            Resource {
                id: "charts",
                label: "Charts",
                read_only: true,
            },
            Resource {
                id: "overview",
                label: "Overview metrics",
                read_only: true,
            },
        ],
    },
];

#[component]
fn CreateKeyDialog(
    project_id: String,
    on_close: Callback<()>,
    on_created: Callback<SecretKey>,
) -> impl IntoView {
    let name = RwSignal::new(String::new());
    let mode = RwSignal::new("full".to_string());
    let levels = RwSignal::new(HashMap::<String, String>::new());
    let name_error = RwSignal::new(None::<String>);
    let perms_error = RwSignal::new(None::<String>);
    let form_error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let project_for_submit = project_id.clone();

    let submit = move |event: web_sys::SubmitEvent| {
        event.prevent_default();
        if busy.get_untracked() {
            return;
        }
        let name_value = name.get_untracked().trim().to_string();
        let custom = mode.get_untracked() == "custom";
        let permissions = if custom {
            levels
                .get_untracked()
                .into_iter()
                .filter(|(_, level)| level != "none")
                .map(|(key, level)| format!("{key}:{level}"))
                .collect::<Vec<_>>()
        } else {
            vec!["*".to_string()]
        };
        let mut errors = 0;
        if name_value.is_empty() {
            name_error.set(Some(
                "Name the key after where it is used, for example Backend production.".to_string(),
            ));
            errors += 1;
        } else {
            name_error.set(None);
        }
        if custom && permissions.is_empty() {
            perms_error.set(Some("Give the key at least one permission.".to_string()));
            errors += 1;
        } else {
            perms_error.set(None);
        }
        if errors > 0 {
            return;
        }
        busy.set(true);
        form_error.set(None);
        let path = format!("/v2/projects/{project_for_submit}/api_keys");
        let on_created = on_created;
        spawn_local(async move {
            match api::post::<SecretKey, _>(
                &path,
                &serde_json::json!({ "name": name_value, "permissions": permissions }),
            )
            .await
            {
                Ok(key) => on_created.run(key),
                Err(failure) => {
                    form_error.set(Some(failure.message));
                    busy.set(false);
                }
            }
        });
    };

    let footer = view! {
        <button type="button" class="btn btn-line" on:click=move |_| on_close.run(())>"Cancel"</button>
        <button type="submit" form="new-key" class="btn btn-dark" disabled=move || busy.get()>{move || if busy.get() { "Creating…" } else { "Create key" }}</button>
    }.into_any();

    let toggle_group = move |domain: &'static str, level: &'static str| {
        let group = GROUPS.iter().find(|group| group.domain == domain);
        if let Some(group) = group {
            levels.update(|levels| {
                for resource in group.resources {
                    let key = format!("{domain}:{}", resource.id);
                    let value = if resource.read_only && level == "read_write" {
                        "read"
                    } else {
                        level
                    };
                    levels.insert(key, value.to_string());
                }
            });
        }
    };

    view! {
        <crate::components::ui::Dialog title="New secret API key" footer=footer on_close=on_close>
            <form id="new-key" class="stack" on:submit=submit novalidate=true>
                <div class="field">
                    <label for="key-name">"Name"</label>
                    <input id="key-name" class="input" maxlength="100" placeholder="Backend production" prop:value=move || name.get() on:input=move |event| { name.set(event_target_value(&event)); name_error.set(None); } aria-invalid=move || name_error.get().is_some().to_string() />
                    <span class="hint">"Only you see this name."</span>
                    {move || name_error.get().map(|error| view! { <span class="err" role="alert">{error}</span> })}
                </div>
                <div class="field">
                    <span class="flabel">"Permissions"</span>
                    <div class="seg" role="group" aria-label="Permissions">
                        <button type="button" aria-pressed=move || (mode.get() == "full").to_string() on:click=move |_| mode.set("full".to_string())>"Full access"</button>
                        <button type="button" aria-pressed=move || (mode.get() == "custom").to_string() on:click=move |_| mode.set("custom".to_string())>"Choose permissions"</button>
                    </div>
                    <span class="hint">{move || if mode.get() == "full" { "Reads and changes everything in this project, like a project admin." } else { "Give the key only what your server needs." }}</span>
                </div>
                {move || (mode.get() == "custom").then(|| view! {
                    <>
                        {GROUPS.iter().map(|group| {
                            let domain = group.domain;
                            view! {
                                <div class="stack tight">
                                    <div class="hrow between">
                                        <b>{group.label}</b>
                                        <span class="hrow">
                                            <button type="button" class="btn btn-ghost" on:click=move |_| toggle_group(domain, "none")>"None"</button>
                                            <button type="button" class="btn btn-ghost" on:click=move |_| toggle_group(domain, "read")>"All read"</button>
                                            {group.resources.iter().any(|resource| !resource.read_only).then(|| view! {
                                                <button type="button" class="btn btn-ghost" on:click=move |_| toggle_group(domain, "read_write")>"All write"</button>
                                            })}
                                        </span>
                                    </div>
                                    <div>
                                        {group.resources.iter().map(|resource| {
                                            let key = format!("{}:{}", group.domain, resource.id);
                                            let key_for_value = key.clone();
                                            let key_for_change = key.clone();
                                            view! {
                                                <div class="perm">
                                                    <span>{resource.label}" "<code>{key.clone()}</code></span>
                                                    <select class="select" aria-label=format!("{} access", resource.label) prop:value=move || levels.get().get(&key_for_value).cloned().unwrap_or_else(|| "none".to_string()) on:change=move |event| {
                                                        let value = event_target_value(&event);
                                                        levels.update(|levels| { levels.insert(key_for_change.clone(), value); });
                                                    }>
                                                        <option value="none">"None"</option>
                                                        <option value="read">"Read"</option>
                                                        {(!resource.read_only).then(|| view! { <option value="read_write">"Read & write"</option> })}
                                                    </select>
                                                </div>
                                            }
                                        }).collect_view()}
                                    </div>
                                </div>
                            }
                        }).collect_view()}
                        {move || perms_error.get().map(|error| view! { <span class="form-err" role="alert">{error}</span> })}
                    </>
                })}
                {move || form_error.get().map(|error| view! { <div class="banner err" role="alert">{error}</div> })}
            </form>
        </crate::components::ui::Dialog>
    }
}

#[component]
fn ShowOnceDialog(project_id: String, key: SecretKey, on_close: Callback<()>) -> impl IntoView {
    let secret = key.key.clone().unwrap_or_default();
    let curl = format!(
        "curl {}/v2/projects/{project_id}/apps \\\n  -H \"Authorization: Bearer {secret}\"",
        setup_lib::api_origin()
    );
    let footer = view! {
        <button type="button" class="btn btn-dark" on:click=move |_| on_close.run(())>"I have copied it"</button>
    }.into_any();
    view! {
        <crate::components::ui::Dialog title="Copy your secret key now" footer=footer on_close=on_close>
            <div class="banner warn">"This is the only time the key is shown. Store it in your server's secrets. If you lose it, revoke it and create a new one."</div>
            <CodeBlock label="Secret key".to_string() code=secret />
            <p class="section-sub">"Try it:"</p>
            <CodeBlock label="Terminal".to_string() code=curl />
        </crate::components::ui::Dialog>
    }
}
