//! New project, ported from `apps/dashboard/src/pages/setup/NewProject.tsx`.

use leptos::prelude::*;
use leptos_router::hooks::use_navigate;
use leptos_router::NavigateOptions;
use wasm_bindgen_futures::spawn_local;

use crate::api::{self, Me};
use crate::components::icons::Mark;
use crate::session::Session;

#[component]
pub fn NewProjectPage() -> impl IntoView {
    let session = expect_context::<Session>();
    let navigate = use_navigate();
    let name = RwSignal::new(String::new());
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);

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
                "/login?next=%2Fprojects%2Fnew",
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
                document.set_title("New project · FullRevenue");
            }
        }
    });
    let submit = Callback::new(move |_| {
        if busy.get_untracked() {
            return;
        }
        let value = name.get_untracked().trim().to_string();
        if value.is_empty() {
            error.set(Some("Give the project a name.".to_string()));
            return;
        }
        if value.chars().count() > 100 {
            error.set(Some("Use 100 characters or fewer.".to_string()));
            return;
        }
        busy.set(true);
        error.set(None);
        let navigate = navigate.clone();
        spawn_local(async move {
            match api::post::<serde_json::Value, _>(
                "/v2/projects",
                &serde_json::json!({ "name": value }),
            )
            .await
            {
                Ok(answer) => {
                    let id = answer
                        .get("id")
                        .and_then(|value| value.as_str())
                        .unwrap_or_default()
                        .to_string();
                    if let Ok(me) = api::get::<Me>("/auth/me").await {
                        session.set_me(me);
                    }
                    navigate(
                        &format!("/projects/{id}/overview"),
                        NavigateOptions::default(),
                    );
                }
                Err(failure) => {
                    error.set(Some(failure.message));
                    busy.set(false);
                }
            }
        });
    });
    let back = move || {
        session.me.get().and_then(|me| {
            me.projects
                .first()
                .map(|project| format!("/projects/{}/overview", project.id))
        })
    };
    view! {
        <main class="auth">
            <form class="auth-card" novalidate=true on:submit=move |event| { event.prevent_default(); submit.run(()); }>
                <Mark size=36 />
                <div>
                    <h1>"Create a project"</h1>
                    <p>"A project holds your apps, products, customers and settings. Put the iOS, Android and web versions of one app in the same project so customers keep their purchases across them."</p>
                </div>
                <div class="field">
                    <label for="project-name">"Project name"</label>
                    <input
                        id="project-name"
                        class="input"
                        autofocus
                        maxlength="100"
                        placeholder="e.g. Scanner"
                        prop:value=move || name.get()
                        aria-invalid=move || error.get().is_some().to_string()
                        on:input=move |event| {
                            name.set(event_target_value(&event));
                            if error.get_untracked().is_some() {
                                error.set(None);
                            }
                        }
                    />
                    <span class="hint">"You can change it later in Project settings."</span>
                    {move || error.get().map(|message| view! { <span class="err" role="alert">{message}</span> })}
                </div>
                <button class="btn btn-dark btn-lg" type="submit" disabled=move || busy.get()>
                    {move || if busy.get() { "Creating…" } else { "Create project" }}
                </button>
                <p>
                    "Moving a project from another FullRevenue server? "
                    <a href="/projects/receive" class="link-u">"Receive a project"</a>"."
                </p>
                {move || back().map(|href| view! {
                    <p><a href=href class="link-u">"Cancel"</a></p>
                })}
            </form>
        </main>
    }
}
