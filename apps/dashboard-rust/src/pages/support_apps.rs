//! The Zendesk support page (/projects/:id/integrations/zendesk), ported from
//! `apps/dashboard/src/pages/setup/SupportApps.tsx`: the private sidebar app and its install state.

use leptos::prelude::*;
use leptos_router::hooks::use_params_map;
use wasm_bindgen_futures::spawn_local;

use crate::api;
use crate::components::ui::{PageHead, Panel};
use crate::fmt;
use crate::pages::integrations_lib::{self, Integration};
use crate::pages::settings_bits::{CopyField, StatusLine};
use crate::pages::setup_ui::KeyValue;
use crate::pages::shell::Shell;

const GUIDE: &str = "https://github.com/fullappio/fullrevenue/blob/main/apps/site-rust/static/docs/guides/support-integrations.md";
const APP_SOURCE: &str =
    "https://github.com/fullappio/fullrevenue/tree/main/integrations/zendesk-app";

fn api_origin() -> String {
    let host = web_sys::window()
        .and_then(|window| window.location().hostname().ok())
        .unwrap_or_default();
    if host == "up.vocostar.com" {
        "https://up.vocostar.com".to_string()
    } else {
        web_sys::window()
            .and_then(|window| window.location().origin().ok())
            .unwrap_or_default()
    }
}

#[component]
pub fn ZendeskPage() -> impl IntoView {
    let params = use_params_map();
    let project = move || params.read().get("id").unwrap_or_default();
    view! { <Zendesk project_id=Signal::derive(project) /> }
}

#[component]
fn Zendesk(project_id: Signal<String>) -> impl IntoView {
    let current = RwSignal::new(None::<Integration>);
    let busy = RwSignal::new(false);
    let reload = RwSignal::new(0_u32);

    Effect::new(move |_| {
        let _ = reload.get();
        let project = project_id.get();
        if project.is_empty() {
            return;
        }
        spawn_local(async move {
            if let Ok(items) = integrations_lib::partners(&project).await {
                current.set(
                    items
                        .into_iter()
                        .find(|integration| integration.kind == "zendesk"),
                );
            }
        });
    });

    let project_for_shell = project_id.get_untracked();
    let project_for_crumbs = project_id.get_untracked();
    let crumbs = view! {
        <>
            <a href=format!("/projects/{project_for_crumbs}/integrations")>"Integrations"</a>
            <span>"/"</span>
            <b>"Zendesk"</b>
        </>
    }
    .into_any();
    let project_for_mark = project_id;
    let mark = Callback::new(move |install: bool| {
        if busy.get_untracked() {
            return;
        }
        busy.set(true);
        let project = project_for_mark.get_untracked();
        let existing = current.get_untracked();
        spawn_local(async move {
            if install {
                let body = serde_json::json!({ "type": "zendesk", "settings": {} });
                let _ = api::post::<Integration, _>(
                    &format!("/v2/projects/{project}/integrations/partners"),
                    &body,
                )
                .await;
            } else if let Some(integration) = existing {
                let _ = api::delete::<serde_json::Value>(&format!(
                    "/v2/projects/{project}/integrations/partners/{}",
                    integration.id
                ))
                .await;
            }
            busy.set(false);
            reload.update(|value| *value += 1);
        });
    });
    let origin = api_origin();
    let origin_for_rows = origin.clone();
    let project_for_rows = project_id;
    let project_for_copy = project_id.get_untracked();
    view! {
        <Shell title="Zendesk" project_id=project_for_shell crumbs=crumbs>
            <div class="page narrow">
                {move || {
                    let installed = current.get();
                    let action = if installed.is_some() {
                        view! { <button type="button" class="btn btn-line" disabled=move || busy.get() on:click=move |_| mark.run(false)>"Mark as not installed"</button> }.into_any()
                    } else {
                        view! { <button type="button" class="btn btn-dark" disabled=move || busy.get() on:click=move |_| mark.run(true)>"Mark as installed"</button> }.into_any()
                    };
                    view! {
                        <PageHead title="Zendesk" sub="A ticket sidebar app with the requester's subscription status, entitlements, total spent, refunds and open Customer Center tickets." actions=action />
                    }.into_any()
                }}
                {move || {
                    let installed = current.get();
                    let rows = vec![
                        ("Status".to_string(), installed.map(|integration| view! {
                            <StatusLine tone="up">"Installed "{fmt::ago(integration.created_at, js_sys::Date::now())}</StatusLine>
                        }.into_any()).unwrap_or_else(|| view! { <StatusLine tone="muted">"Not installed yet"</StatusLine> }.into_any())),
                        ("Project ID".to_string(), view! { <span class="mono">{project_for_rows.get()}</span> }.into_any()),
                        ("API URL".to_string(), view! { <span class="mono">{origin_for_rows.clone()}</span> }.into_any()),
                    ];
                    view! { <KeyValue rows=rows /> }.into_any()
                }}
                <Panel title="Install the sidebar app".to_string() link=view! {
                    <a href=format!("{GUIDE}#zendesk") target="_blank" rel="noreferrer">"Guide →"</a>
                }.into_any()>
                    <div class="stack">
                        <ol class="steps">
                            <li><a class="link-u" href=format!("/projects/{project_for_copy}/api-keys")>"Create a secret API key"</a>" with only the "<b>"customer_information:customers:read"</b>" permission."</li>
                            <li>"Download the app from "<a class="link-u" href=APP_SOURCE target="_blank" rel="noreferrer">"integrations/zendesk-app"</a>" and upload it as a private app in Zendesk (Admin Center › Apps and integrations › Zendesk Support apps › Upload private app), or run "<code>"zcli apps:create"</code>"."</li>
                            <li>"Enter the API URL, the project ID and the secret key in the app's settings. Zendesk keeps the key as a secure setting, so agents' browsers never see it. A self-hosted server must also be added to "<code>"domainWhitelist"</code>" in "<code>"manifest.json"</code>"."</li>
                        </ol>
                        <CopyField value=project_for_copy.clone() label="project ID".to_string() />

                    </div>
                </Panel>
            </div>
        </Shell>
    }
}
