//! Receive a project, ported from `apps/dashboard/src/pages/ReceiveProject.tsx`: an import token
//! and the moves into this server.

use leptos::prelude::*;
use leptos_router::hooks::use_navigate;
use leptos_router::NavigateOptions;
use wasm_bindgen_futures::spawn_local;

use crate::api;
use crate::components::icons::Mark;
use crate::components::ui::Tag;
use crate::pages::settings_bits::{CodeBlock, CopyButton};
use crate::session::Session;

#[derive(Clone, Debug, Default, serde::Deserialize)]
struct ImportToken {
    #[serde(default)]
    token: String,
    #[serde(default)]
    url: String,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
struct Import {
    #[serde(default)]
    id: String,
    #[serde(default)]
    status: String,
    #[serde(default)]
    project_id: Option<String>,
    #[serde(default)]
    source_url: Option<String>,
    #[serde(default)]
    files_done: std::collections::HashMap<String, String>,
    #[serde(default)]
    files_total: f64,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
struct Imports {
    #[serde(default)]
    items: Vec<Import>,
}

#[component]
pub fn ReceiveProjectPage() -> impl IntoView {
    let session = expect_context::<Session>();
    let navigate = use_navigate();
    let token = RwSignal::new(None::<ImportToken>);
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let imports = RwSignal::new(Vec::<Import>::new());
    let reload = RwSignal::new(0_u32);

    Effect::new(move |_| {
        if session.signed_in() {
            session.ensure_me();
        }
    });
    let navigate_for_auth = navigate.clone();
    Effect::new(move |_| {
        if session.me_error.get().is_some()
            || (session.config.get().is_some() && !session.signed_in())
        {
            navigate_for_auth(
                "/login?next=%2Fprojects%2Freceive",
                NavigateOptions {
                    replace: true,
                    ..Default::default()
                },
            );
        }
    });
    Effect::new(move |_| {
        if let Some(window) = web_sys::window() {
            if let Some(document) = window.document() {
                document.set_title("Receive a project · FullRevenue");
            }
        }
    });
    Effect::new(move |_| {
        if session.me.get().is_none() {
            return;
        }
        let _ = reload.get();
        spawn_local(async move {
            if let Ok(answer) = api::get::<Imports>("/v2/imports").await {
                imports.set(answer.items);
            }
        });
    });
    let create = Callback::new(move |_| {
        if busy.get_untracked() {
            return;
        }
        busy.set(true);
        error.set(None);
        spawn_local(async move {
            match api::post::<ImportToken, _>("/v2/imports/tokens", &serde_json::json!({})).await {
                Ok(answer) => {
                    token.set(Some(answer));
                    reload.update(|value| *value += 1);
                }
                Err(failure) => error.set(Some(failure.message)),
            }
            busy.set(false);
        });
    });
    let here = move || {
        token
            .get()
            .map(|token| token.url)
            .filter(|url| !url.is_empty())
            .unwrap_or_else(|| {
                let cloud = session
                    .me
                    .get()
                    .and_then(|me| me.account)
                    .map(|account| account.edition == "cloud")
                    .unwrap_or(false);
                if cloud {
                    "https://up.vocostar.com".to_string()
                } else {
                    web_sys::window()
                        .and_then(|window| window.location().origin().ok())
                        .unwrap_or_default()
                }
            })
    };
    let back = move || {
        session
            .me
            .get()
            .and_then(|me| {
                me.projects
                    .first()
                    .map(|project| format!("/projects/{}/overview", project.id))
            })
            .unwrap_or_else(|| "/projects/new".to_string())
    };
    view! {
        <main class="auth">
            <section class="auth-card wide" aria-label="Receive a project">
                <Mark size=36 />
                <div>
                    <h1>"Receive a project"</h1>
                    <p>"Move a project here from another FullRevenue server, with its customers, purchases, SDK keys and webhooks. Create an import token, then start the move on the old server (Project settings → Export and move) or with the command line."</p>
                </div>
                {move || match token.get() {
                    None => view! {
                        <button type="button" class="btn btn-dark btn-lg" disabled=busy.get() || session.me.get().is_none() on:click=move |_| create.run(())>
                            {move || if busy.get() { "Creating…" } else { "Create import token" }}
                        </button>
                    }.into_any(),
                    Some(token) => {
                        let here = here();
                        let code = format!(
                            "fullrevenue-cli move --from <old server URL> --to {here} --dry-run\nfullrevenue-cli move --from <old server URL> --to {here}\nfullrevenue-cli move --from <old server URL> --to {here} --finish"
                        );
                        view! {
                            <div class="stack">
                                <div class="banner ok" role="status">"Copy the token now: it is shown once and works for 24 hours."</div>
                                <div class="field">
                                    <span class="flabel">"Import token"</span>
                                    <div class="hrow">
                                        <code class="mono token-box" data-token=true>{token.token.clone()}</code>
                                        <CopyButton value=token.token label="Copy import token".to_string() />
                                    </div>
                                    <span class="hint">"Anyone with this token can move a project into your account here. Keep it private."</span>
                                </div>
                                <CodeBlock label="From a terminal".to_string() code=code />
                                <p class="hint">"The CLI asks for the old project's secret API key and this token, and hides what you type."</p>
                            </div>
                        }.into_any()
                    }
                }}
                {move || error.get().map(|message| view! { <div class="banner err" role="alert">{message}</div> })}
                {move || {
                    let live = imports.get().into_iter().filter(|import| import.status != "open").collect::<Vec<_>>();
                    (!live.is_empty()).then(|| view! {
                        <div class="stack" aria-label="Moves into this server">
                            <b>"Moves into this server"</b>
                            {live.into_iter().map(|import| {
                                let copied = import.files_done.len() as f64;
                                let status = import.status.clone();
                                let project_id = import.project_id.clone();
                                let source_url = import.source_url.clone();
                                view! {
                                    <div class="hrow" data-import=import.id.clone()>
                                        <span class="mono">{project_id.clone().unwrap_or_else(|| "…".to_string())}</span>
                                        {if status == "finished" {
                                            view! { <Tag tone="up">"Live"</Tag> }.into_any()
                                        } else if status == "importing" {
                                            view! {
                                                <Tag tone="info">
                                                    {if import.files_total > 0.0 && copied >= import.files_total {
                                                        "Copied, not live yet".to_string()
                                                    } else {
                                                        format!("Copying {}/{}", copied, import.files_total)
                                                    }}
                                                </Tag>
                                            }.into_any()
                                        } else {
                                            let status = status.clone();
                                            view! { <Tag>{status}</Tag> }.into_any()
                                        }}
                                        {source_url.map(|url| view! { <span class="subtle">"from "{url}</span> })}
                                        {project_id.filter(|_| status == "finished" || status == "importing").map(|id| view! {
                                            <a href=format!("/projects/{id}/overview")>"Open"</a>
                                        })}
                                    </div>
                                }
                            }).collect_view()}
                        </div>
                    })
                }}
                <p><a href=back() class="link-u">"Back to the dashboard"</a></p>
            </section>
        </main>
    }
}
