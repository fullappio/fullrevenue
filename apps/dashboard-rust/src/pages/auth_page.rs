//! Project Auth (/projects/:id/auth), ported from `apps/dashboard/src/pages/auth/AuthPage.tsx`:
//! project settings, providers with add/edit/test/delete, sign-in snippets and recent identities.

use leptos::prelude::*;
use leptos_router::hooks::use_params_map;
use wasm_bindgen_futures::spawn_local;

use crate::api;
use crate::components::icons::Icon;
use crate::components::ui::{Dialog, EmptyState, Menu, MenuItem, Tag};
use crate::fmt;
use crate::pages::lifecycle_ui::Segmented;
use crate::pages::settings_bits::CodeBlock;
use crate::pages::settings_ui::{ConfirmDialog, Switch};
use crate::pages::shell::Shell;

const DOCS: &str =
    "https://github.com/fullappio/fullrevenue/blob/main/apps/site-rust/static/docs/guides/auth.md";

#[derive(Clone, Debug, Default, serde::Deserialize)]
struct Settings {
    #[serde(default)]
    enabled: bool,
    #[serde(default)]
    allow_anonymous: bool,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
struct Provider {
    #[serde(default)]
    id: String,
    #[serde(rename = "kind", default)]
    kind: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    issuer: String,
    #[serde(default)]
    audiences: Vec<String>,
    #[serde(default)]
    firebase_project_id: Option<String>,
    #[serde(default)]
    jwks_url: Option<String>,
    #[serde(default)]
    jwks_source: String,
    #[serde(default)]
    app_user_id_claim: String,
    #[serde(default)]
    app_user_id_prefix: String,
    #[serde(default)]
    enabled: bool,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
struct Providers {
    #[serde(default)]
    items: Vec<Provider>,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
struct Identity {
    #[serde(default)]
    provider_id: String,
    #[serde(default)]
    subject: String,
    #[serde(default)]
    app_user_id: String,
    #[serde(default)]
    logins: f64,
    #[serde(default)]
    last_login_at: f64,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
struct Identities {
    #[serde(default)]
    items: Vec<Identity>,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
struct TestResult {
    #[serde(default)]
    valid: bool,
    #[serde(default)]
    app_user_id: Option<String>,
    #[serde(default)]
    linked: bool,
    #[serde(default)]
    claims: Option<serde_json::Value>,
    #[serde(default)]
    error: Option<String>,
}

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
pub fn AuthSettingsPage() -> impl IntoView {
    let params = use_params_map();
    let project = move || params.read().get("id").unwrap_or_default();
    view! { <AuthSettings project_id=Signal::derive(project) /> }
}

#[component]
fn AuthSettings(project_id: Signal<String>) -> impl IntoView {
    let settings = RwSignal::new(None::<Settings>);
    let settings_error = RwSignal::new(None::<String>);
    let providers = RwSignal::new(None::<Vec<Provider>>);
    let identities = RwSignal::new(None::<Vec<Identity>>);
    let language = RwSignal::new("curl".to_string());
    let load = RwSignal::new(0_u32);
    let editing = RwSignal::new(None::<Option<Provider>>);
    let testing = RwSignal::new(None::<Provider>);
    let deleting = RwSignal::new(None::<Provider>);

    Effect::new(move |_| {
        let _ = load.get();
        let project = project_id.get();
        if project.is_empty() {
            return;
        }
        let project_settings = project.clone();
        spawn_local(async move {
            match api::get::<Settings>(&format!("/v2/projects/{project_settings}/auth/settings"))
                .await
            {
                Ok(answer) => {
                    settings_error.set(None);
                    settings.set(Some(answer));
                }
                Err(failure) => settings_error.set(Some(failure.message)),
            }
        });
        let project_providers = project.clone();
        spawn_local(async move {
            if let Ok(answer) = api::get::<Providers>(&format!(
                "/v2/projects/{project_providers}/auth/providers?limit=100"
            ))
            .await
            {
                providers.set(Some(answer.items));
            }
        });
        spawn_local(async move {
            if let Ok(answer) =
                api::get::<Identities>(&format!("/v2/projects/{project}/auth/identities?limit=20"))
                    .await
            {
                identities.set(Some(answer.items));
            }
        });
    });

    let save = Callback::new(move |(key, value): (&'static str, bool)| {
        let project = project_id.get_untracked();
        spawn_local(async move {
            let body = serde_json::json!({ key: value });
            match api::post::<Settings, _>(&format!("/v2/projects/{project}/auth/settings"), &body)
                .await
            {
                Ok(answer) => settings.set(Some(answer)),
                Err(failure) => settings_error.set(Some(failure.message)),
            }
        });
    });
    let toggle = Callback::new(move |provider: Provider| {
        let project = project_id.get_untracked();
        spawn_local(async move {
            let body = serde_json::json!({ "enabled": !provider.enabled });
            if api::post::<serde_json::Value, _>(
                &format!("/v2/projects/{project}/auth/providers/{}", provider.id),
                &body,
            )
            .await
            .is_ok()
            {
                load.update(|value| *value += 1);
            }
        });
    });

    let project_for_shell = project_id.get_untracked();
    let project_for_view = project_id;
    view! {
        <Shell title="Auth" project_id=project_for_shell>
            <div class="page">
                <div class="head">
                    <div>
                        <h1>"Auth"</h1>
                        <p>"Sign users in with Firebase or any OpenID Connect provider and link them to their subscriptions. "<Tag tone="info">"Beta"</Tag></p>
                    </div>
                </div>
                <section class="au-hero" aria-labelledby="au-title">
                    <div class="stack">
                        <div>
                            <h2 id="au-title">"Skip building your own auth"</h2>
                            <p>"Your app sends the ID token it already has. FullRevenue checks it with the provider's keys, signs the user in as their app user ID and hands back a token that reads their purchases, attributes and balances. No backend required."</p>
                        </div>
                        {move || match settings_error.get() {
                            Some(message) => view! { <div class="banner err" role="alert">{message}</div> }.into_any(),
                            None => view! {
                                <div class="stack tight">
                                    {move || {
                                        let enabled = settings.get().map(|settings| settings.enabled).unwrap_or(false);
                                        view! {
                                            <Switch
                                                checked=Signal::derive(move || enabled)
                                                label=if enabled { "Auth is on for this project".to_string() } else { "Auth is off for this project".to_string() }
                                                on_click=Callback::new(move |value| save.run(("enabled", value)))
                                                disabled=settings.get().is_none()
                                            />
                                        }
                                    }}
                                    <Switch
                                        checked=Signal::derive(move || settings.get().map(|settings| settings.allow_anonymous).unwrap_or(false))
                                        label="Allow anonymous sign-in".to_string()
                                        on_click=Callback::new(move |value| save.run(("allow_anonymous", value)))
                                        disabled=settings.get().is_none()
                                    />
                                </div>
                            }.into_any(),
                        }}
                    </div>
                    <div class="au-flow" aria-hidden="true">
                        <span>"ID token"</span><i></i><span class="on"><b></b>"FullRevenue"</span><i></i><span>"app user ID"</span>
                    </div>
                </section>
                <div class="au-cards">
                    <div class="card"><div class="card-h"><Icon name="auth" /><b>"Drop in your authentication provider"</b></div><p>"Connect Firebase or any OpenID Connect provider. FullRevenue verifies tokens and maps each identity to an app user ID."</p><a class="linkbtn" href=format!("{DOCS}#providers") target="_blank" rel="noreferrer">"Learn more →"</a></div>
                    <div class="card"><div class="card-h"><Icon name="customers" /><b>"Read customer attributes in your app"</b></div><p>"Attributes your app set through the SDK come back with the access token, so you can personalise without a round trip to your server."</p><a class="linkbtn" href=format!("{DOCS}#attributes") target="_blank" rel="noreferrer">"Learn more →"</a></div>
                    <div class="card"><div class="card-h"><Icon name="dollar" /><b>"Build on top of identity"</b></div><p>"Read a signed-in user's in-app currency balances and entitlements from your backend by their provider user ID."</p><a class="linkbtn" href=format!("{DOCS}#backend") target="_blank" rel="noreferrer">"Learn more →"</a></div>
                </div>
                <section class="panel" id="providers">
                    <div class="ph"><b>"Identity providers"</b><button type="button" class="btn btn-dark" on:click=move |_| editing.set(Some(None))><Icon name="plus" />"Add provider"</button></div>
                    {move || match providers.get() {
                        None => view! { <div class="pb subtle">"Loading…"</div> }.into_any(),
                        Some(list) if list.is_empty() => view! {
                            <div class="pb"><EmptyState title="No identity provider yet" text="Add Firebase or an OpenID Connect provider such as Auth0, Clerk, Supabase, Cognito, Google or Sign in with Apple." /></div>
                        }.into_any(),
                        Some(list) => view! {
                            <div class="tbl">
                                <table>
                                    <thead><tr><th>"Provider"</th><th class="hide-sm">"Issuer"</th><th class="hide-sm">"App user ID"</th><th>"Status"</th><th aria-label="Actions"></th></tr></thead>
                                    <tbody>{list.into_iter().map(|provider| {
                                        let menu_provider = provider.clone();
                                        let test_provider = provider.clone();
                                        let edit_provider = provider.clone();
                                        let toggle_provider = provider.clone();
                                        let delete_provider = provider.clone();
                                        let menu_label = format!("Actions for {}", provider.name);
                                        let items = vec![
                                            MenuItem::action("Test a token", "check", Callback::new(move |_| testing.set(Some(test_provider.clone())))),
                                            MenuItem::action("Edit", "edit", Callback::new(move |_| editing.set(Some(Some(edit_provider.clone()))))),
                                            MenuItem::action(if menu_provider.enabled { "Turn off" } else { "Turn on" }, "refresh", Callback::new(move |_| toggle.run(toggle_provider.clone()))),
                                            MenuItem::separator(),
                                            MenuItem { danger: true, ..MenuItem::action("Delete", "trash", Callback::new(move |_| deleting.set(Some(delete_provider.clone())))) },
                                        ];
                                        view! {
                                            <tr>
                                                <td><b>{provider.name.clone()}</b><div class="subtle">{if provider.kind == "firebase" { "Firebase" } else { "OpenID Connect" }}</div></td>
                                                <td class="hide-sm"><code>{provider.issuer.clone()}</code><div class="subtle">"Keys: "{if provider.jwks_source == "configured" { "JWKS URL" } else if provider.jwks_source == "firebase" { "Google's published keys" } else { "discovery" }}</div></td>
                                                <td class="hide-sm"><code>{provider.app_user_id_prefix.clone()}"{"{provider.app_user_id_claim}"}"</code></td>
                                                <td><Tag tone=if provider.enabled { "up" } else { "muted" }>{if provider.enabled { "On" } else { "Off" }}</Tag></td>
                                                <td class="actions-cell"><Menu label=menu_label items=items /></td>
                                            </tr>
                                        }
                                    }).collect_view()}</tbody>
                                </table>
                            </div>
                        }.into_any(),
                    }}
                    {move || {
                        let enabled = settings.get().map(|settings| settings.enabled).unwrap_or(false);
                        let has_providers = providers.get().map(|list| !list.is_empty()).unwrap_or(false);
                        (has_providers && !enabled).then(|| view! {
                            <div class="pb"><div class="banner warn" role="status">"Auth is off, so these providers refuse every sign-in. Turn Auth on above."</div></div>
                        })
                    }}
                </section>
                <section class="panel" id="attributes">
                    <div class="ph"><b>"Sign in from your app"</b>
                        <Segmented label="Language".to_string() value=Signal::derive(move || language.get()) options=vec![("curl".to_string(),"curl".to_string()),("swift".to_string(),"Swift".to_string()),("kotlin".to_string(),"Kotlin".to_string()),("js".to_string(),"JavaScript".to_string())] on_change=Callback::new(move |value| language.set(value)) />
                    </div>
                    <div class="pb stack">
                        <p class="section-sub">"Call "<code>"POST /v1/auth/login"</code>" with your app's "<b>"public"</b>" SDK key and the provider's ID token. The access token lasts one hour; refresh it with "<code>"POST /v1/auth/token"</code>" and sign out with "<code>"POST /v1/auth/revoke"</code>". Pass the anonymous app user ID as "<code>"link_to_id"</code>" and purchases made before sign-in move to the user, like "<code>"logIn"</code>"."</p>
                        {move || {
                            let code = snippets(&api_origin());
                            let (label, text) = match language.get().as_str() {
                                "swift" => ("swift", code.swift),
                                "kotlin" => ("kotlin", code.kotlin),
                                "js" => ("js", code.js),
                                _ => ("curl", code.curl),
                            };
                            view! { <CodeBlock label=format!("{label} sign-in snippet") code=text /> }
                        }}
                    </div>
                </section>
                <section class="panel" id="backend">
                    <div class="ph"><b>"Recent sign-ins"</b><a class="link" href=format!("{DOCS}#backend") target="_blank" rel="noreferrer">"Backend API →"</a></div>
                    {move || match identities.get() {
                        None => view! { <div class="pb subtle">"Loading…"</div> }.into_any(),
                        Some(list) if list.is_empty() => view! {
                            <div class="pb"><p class="subtle">"No one has signed in with a provider yet. Anonymous sign-ins are not listed here. Your backend can read a user's balances with "<code>{format!("GET /v2/projects/{}/auth/identities/{{provider_id}}/{{subject}}", project_for_view.get())}</code>" and a secret key."</p></div>
                        }.into_any(),
                        Some(list) => {
                            let known = providers.get().unwrap_or_default();
                            view! {
                                <div class="tbl"><table>
                                    <thead><tr><th>"App user ID"</th><th class="hide-sm">"Provider"</th><th class="hide-sm">"Subject"</th><th>"Last sign-in"</th><th class="hide-sm" style="text-align: right">"Sign-ins"</th></tr></thead>
                                    <tbody>{list.into_iter().map(|identity| {
                                        let name = known.iter().find(|provider| provider.id == identity.provider_id).map(|provider| provider.name.clone()).unwrap_or_else(|| identity.provider_id.clone());
                                        let href = format!("/projects/{}/customers/{}", project_for_view.get(), crate::fmt::encode_uri_component(&identity.app_user_id));
                                        view! {
                                            <tr>
                                                <td class="mono"><a href=href>{identity.app_user_id.clone()}</a></td>
                                                <td class="hide-sm">{name}</td>
                                                <td class="hide-sm mono">{identity.subject.clone()}</td>
                                                <td>{fmt::ago(identity.last_login_at, js_sys::Date::now())}</td>
                                                <td class="hide-sm mono" style="text-align: right">{fmt::int(identity.logins)}</td>
                                            </tr>
                                        }
                                    }).collect_view()}</tbody>
                                </table></div>
                            }.into_any()
                        },
                    }}
                </section>
            </div>
            {move || editing.get().map(|initial| view! {
                <ProviderDialog
                    project_id=project_for_view.get_untracked()
                    initial=initial
                    on_close=Callback::new(move |_| editing.set(None))
                    on_saved=Callback::new(move |_| {
                        editing.set(None);
                        load.update(|value| *value += 1);
                    })
                />
            })}
            {move || testing.get().map(|provider| view! {
                <TestDialog
                    project_id=project_for_view.get_untracked()
                    provider=provider
                    on_close=Callback::new(move |_| testing.set(None))
                />
            })}
            {move || deleting.get().map(|provider| {
                let project = project_for_view.get_untracked();
                let id = provider.id.clone();
                let name = provider.name.clone();
                let confirm = Callback::new(move |()| {
                    let project = project.clone();
                    let id = id.clone();
                    spawn_local(async move {
                        if api::delete::<serde_json::Value>(&format!("/v2/projects/{project}/auth/providers/{id}")).await.is_ok() {
                            load.update(|value| *value += 1);
                        }
                    });
                    deleting.set(None);
                });
                view! {
                    <ConfirmDialog
                        title=format!("Delete {name}?")
                        confirm_label="Delete provider".to_string()
                        danger=true
                        on_confirm=confirm
                        on_close=Callback::new(move |_| deleting.set(None))
                    >
                        "Everyone signed in through it is signed out, and its identity links are removed. Their app user IDs, purchases and balances stay."
                    </ConfirmDialog>
                }
            })}
        </Shell>
    }
}

#[component]
fn ProviderDialog(
    project_id: String,
    initial: Option<Provider>,
    on_close: Callback<()>,
    on_saved: Callback<()>,
) -> impl IntoView {
    let startup = initial.clone();
    let kind = RwSignal::new(
        initial
            .as_ref()
            .map(|provider| provider.kind.clone())
            .unwrap_or_else(|| "firebase".to_string()),
    );
    let name = RwSignal::new(
        initial
            .as_ref()
            .map(|provider| provider.name.clone())
            .unwrap_or_default(),
    );
    let firebase_project_id = RwSignal::new(
        initial
            .as_ref()
            .and_then(|provider| provider.firebase_project_id.clone())
            .unwrap_or_default(),
    );
    let issuer = RwSignal::new(
        initial
            .as_ref()
            .filter(|provider| provider.kind == "oidc")
            .map(|provider| provider.issuer.clone())
            .unwrap_or_default(),
    );
    let audiences = RwSignal::new(
        initial
            .as_ref()
            .filter(|provider| provider.kind == "oidc")
            .map(|provider| provider.audiences.join(", "))
            .unwrap_or_default(),
    );
    let jwks = RwSignal::new(
        initial
            .as_ref()
            .filter(|provider| provider.jwks_source == "configured")
            .and_then(|provider| provider.jwks_url.clone())
            .unwrap_or_default(),
    );
    let claim = RwSignal::new(
        initial
            .as_ref()
            .map(|provider| provider.app_user_id_claim.clone())
            .filter(|claim| !claim.is_empty())
            .unwrap_or_else(|| "sub".to_string()),
    );
    let prefix = RwSignal::new(
        initial
            .as_ref()
            .map(|provider| provider.app_user_id_prefix.clone())
            .unwrap_or_default(),
    );
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<(Option<String>, String)>);
    let editing = startup.is_some();
    let startup_for_title = startup.clone();
    let project = project_id;
    let save = Callback::new(move |()| {
        let initial = startup.clone();
        if busy.get_untracked() {
            return;
        }
        busy.set(true);
        error.set(None);
        let project = project.clone();
        let initial = initial.clone();
        let kind = kind.get_untracked();
        let name = name.get_untracked();
        let claim = claim.get_untracked();
        let prefix = prefix.get_untracked();
        let firebase = firebase_project_id.get_untracked();
        let issuer = issuer.get_untracked();
        let audiences = audiences.get_untracked();
        let jwks = jwks.get_untracked();
        spawn_local(async move {
            let mut body = serde_json::Map::new();
            if initial.is_none() {
                body.insert("kind".to_string(), serde_json::json!(kind));
            }
            if !name.trim().is_empty() {
                body.insert("name".to_string(), serde_json::json!(name.trim()));
            }
            body.insert(
                "app_user_id_claim".to_string(),
                serde_json::json!(if claim.trim().is_empty() {
                    "sub".to_string()
                } else {
                    claim.trim().to_string()
                }),
            );
            body.insert(
                "app_user_id_prefix".to_string(),
                serde_json::json!(prefix.trim()),
            );
            if kind == "firebase" {
                body.insert(
                    "firebase_project_id".to_string(),
                    serde_json::json!(firebase.trim()),
                );
            } else {
                let audiences = audiences
                    .split(|character: char| character.is_whitespace() || character == ',')
                    .filter(|part| !part.is_empty())
                    .map(str::to_string)
                    .collect::<Vec<_>>();
                body.insert("issuer".to_string(), serde_json::json!(issuer.trim()));
                body.insert("audiences".to_string(), serde_json::json!(audiences));
                body.insert(
                    "jwks_url".to_string(),
                    if jwks.trim().is_empty() {
                        serde_json::Value::Null
                    } else {
                        serde_json::json!(jwks.trim())
                    },
                );
            }
            let path = match initial {
                Some(provider) => {
                    format!("/v2/projects/{project}/auth/providers/{}", provider.id)
                }
                None => format!("/v2/projects/{project}/auth/providers"),
            };
            match api::post::<serde_json::Value, _>(&path, &serde_json::Value::Object(body)).await {
                Ok(_) => on_saved.run(()),
                Err(failure) => {
                    let parameter = failure
                        .body
                        .get("param")
                        .and_then(|param| param.as_str())
                        .map(|param| param.split('.').next().unwrap_or(param).to_string());
                    error.set(Some((parameter, failure.message)));
                    busy.set(false);
                }
            }
        });
    });
    let save_click = save;
    let save_submit = save;
    let field_error = move |key: &str| -> Option<String> {
        error
            .get()
            .filter(|(parameter, _)| parameter.as_deref() == Some(key))
            .map(|(_, message)| message)
    };
    let general_error = move || {
        error.get().and_then(|(parameter, message)| {
            let known = matches!(
                parameter.as_deref(),
                Some("firebase_project_id")
                    | Some("issuer")
                    | Some("audiences")
                    | Some("jwks_url")
                    | Some("app_user_id_claim")
                    | Some("app_user_id_prefix")
            );
            (!known).then_some(message)
        })
    };
    let close = on_close;
    let footer = view! {
        <button type="button" class="btn btn-line" disabled=move || busy.get() on:click=move |_| close.run(())>"Cancel"</button>
        <button type="button" class="btn btn-dark" disabled=move || busy.get() on:click=move |_| save_click.run(())>{move || if busy.get() { "Saving…".to_string() } else if editing { "Save provider".to_string() } else { "Add provider".to_string() }}</button>
    }
    .into_any();
    view! {
        <Dialog title=if editing { format!("Edit {}", startup_for_title.as_ref().map(|provider| provider.name.clone()).unwrap_or_default()) } else { "Add identity provider".to_string() } footer=footer on_close=Callback::new(move |_| if !busy.get_untracked() { close.run(()) })>
            <form class="stack" on:submit=move |event: web_sys::SubmitEvent| { event.prevent_default(); save_submit.run(()); }>
                {(!editing).then(|| view! {
                    <Segmented label="Provider type".to_string() value=Signal::derive(move || kind.get()) options=vec![("firebase".to_string(),"Firebase".to_string()),("oidc".to_string(),"OpenID Connect".to_string())] on_change=Callback::new(move |value| kind.set(value)) />
                })}
                {move || if kind.get() == "firebase" {
                    view! {
                        <div class="field">
                            <label for="ap-fid">"Firebase project ID"</label>
                            <input id="ap-fid" class="input mono" autofocus placeholder="my-app-1a2b3" prop:value=move || firebase_project_id.get() on:input=move |event| firebase_project_id.set(event_target_value(&event)) />
                            <span class="hint">"Firebase console › Project settings › General. Tokens must come from this project."</span>
                            {field_error("firebase_project_id").map(|message| view! { <span class="err" role="alert">{message}</span> })}
                        </div>
                    }.into_any()
                } else {
                    view! {
                        <>
                            <div class="field">
                                <label for="ap-iss">"Issuer URL"</label>
                                <input id="ap-iss" class="input mono" autofocus placeholder="https://" prop:value=move || issuer.get() on:input=move |event| issuer.set(event_target_value(&event)) />
                                <span class="hint">"Exactly the iss claim of your ID tokens, such as https://your-tenant.auth0.com/ or https://accounts.google.com."</span>
                                {field_error("issuer").map(|message| view! { <span class="err" role="alert">{message}</span> })}
                            </div>
                            <div class="field">
                                <label for="ap-aud">"Audiences"</label>
                                <input id="ap-aud" class="input mono" prop:value=move || audiences.get() on:input=move |event| audiences.set(event_target_value(&event)) />
                                <span class="hint">"Client IDs your app's tokens are issued to (the aud claim), separated by commas."</span>
                                {field_error("audiences").map(|message| view! { <span class="err" role="alert">{message}</span> })}
                            </div>
                            <div class="field">
                                <label for="ap-jwks">"JWKS URL (optional)"</label>
                                <input id="ap-jwks" class="input mono" placeholder="https://" prop:value=move || jwks.get() on:input=move |event| jwks.set(event_target_value(&event)) />
                                <span class="hint">"Leave empty to read jwks_uri from the issuer's /.well-known/openid-configuration."</span>
                                {field_error("jwks_url").map(|message| view! { <span class="err" role="alert">{message}</span> })}
                            </div>
                        </>
                    }.into_any()
                }}
                <div class="hrow" style="align-items: flex-start">
                    <div class="field">
                        <label for="ap-claim">"App user ID claim"</label>
                        <input id="ap-claim" class="input mono" style="width: 160px" prop:value=move || claim.get() on:input=move |event| claim.set(event_target_value(&event)) />
                        <span class="hint">"sub is stable; email changes when the user changes it."</span>
                        {field_error("app_user_id_claim").map(|message| view! { <span class="err" role="alert">{message}</span> })}
                    </div>
                    <div class="field">
                        <label for="ap-prefix">"Prefix (optional)"</label>
                        <input id="ap-prefix" class="input mono" style="width: 160px" prop:value=move || prefix.get() on:input=move |event| prefix.set(event_target_value(&event)) />
                        <span class="hint">"Added in front, such as firebase:."</span>
                        {field_error("app_user_id_prefix").map(|message| view! { <span class="err" role="alert">{message}</span> })}
                    </div>
                </div>
                <p class="section-sub">"Example: a user with "{move || if claim.get().is_empty() { "sub".to_string() } else { claim.get() }}<code>"abc123"</code>" signs in as app user ID "<code>{move || format!("{}{}", prefix.get(), "abc123")}</code>". Users who already signed in keep their app user ID if you change this later."</p>
                <div class="field">
                    <label for="ap-name">"Name (optional)"</label>
                    <input id="ap-name" class="input" maxlength="60" prop:value=move || name.get() on:input=move |event| name.set(event_target_value(&event)) />
                </div>
                {move || general_error().map(|message| view! { <div class="banner err" role="alert">{message}</div> })}
                <button type="submit" hidden></button>
            </form>
        </Dialog>
    }
}

#[component]
fn TestDialog(project_id: String, provider: Provider, on_close: Callback<()>) -> impl IntoView {
    let token = RwSignal::new(String::new());
    let busy = RwSignal::new(false);
    let result = RwSignal::new(None::<TestResult>);
    let error = RwSignal::new(None::<String>);
    let run = {
        let project = project_id;
        let provider_id = provider.id.clone();
        move || {
            if busy.get_untracked() || token.get_untracked().trim().is_empty() {
                return;
            }
            busy.set(true);
            error.set(None);
            let project = project.clone();
            let provider_id = provider_id.clone();
            let id_token = token.get_untracked().trim().to_string();
            spawn_local(async move {
                let body = serde_json::json!({ "id_token": id_token });
                match api::post::<TestResult, _>(
                    &format!("/v2/projects/{project}/auth/providers/{provider_id}/actions/test"),
                    &body,
                )
                .await
                {
                    Ok(answer) => result.set(Some(answer)),
                    Err(failure) => error.set(Some(failure.message)),
                }
                busy.set(false);
            });
        }
    };
    let run = std::rc::Rc::new(run);
    let run_click = run.clone();
    let close = on_close;
    let footer = view! {
        <button type="button" class="btn btn-line" on:click=move |_| close.run(())>"Close"</button>
        <button type="button" class="btn btn-dark" disabled=move || busy.get() || token.get().trim().is_empty() on:click=move |_| run_click()>{move || if busy.get() { "Checking…".to_string() } else { "Check token".to_string() }}</button>
    }
    .into_any();
    let title = format!("Test a token for {}", provider.name);
    view! {
        <Dialog title=title footer=footer on_close=on_close>
            <div class="stack">
                <p class="section-sub">"Paste an ID token from your app. It is checked exactly like a sign-in, but nobody is signed in and nothing is stored."</p>
                <div class="field">
                    <label for="tt-token">"ID token"</label>
                    <textarea id="tt-token" class="textarea" rows="5" spellcheck="false" placeholder="eyJhbGciOi…" prop:value=move || token.get() on:input=move |event| {
                        token.set(event_target_value(&event));
                        result.set(None);
                    }></textarea>
                </div>
                {move || error.get().map(|message| view! { <div class="banner err" role="alert">{message}</div> })}
                {move || result.get().map(|answer| {
                    if answer.valid {
                        view! {
                            <div class="stack tight" role="status">
                                <div class="banner ok"><Icon name="check" /><span>"Valid. Signs in as "<code>{answer.app_user_id.clone().unwrap_or_default()}</code>{if answer.linked { " (already linked)" } else { "" }}"."</span></div>
                                <pre class="au-claims">{serde_json::to_string_pretty(&answer.claims.unwrap_or(serde_json::Value::Null)).unwrap_or_default()}</pre>
                            </div>
                        }.into_any()
                    } else {
                        view! { <div class="banner err" role="alert">"Not accepted: "{answer.error.unwrap_or_default()}</div> }.into_any()
                    }
                })}
            </div>
        </Dialog>
    }
}

struct Snippets {
    curl: String,
    swift: String,
    kotlin: String,
    js: String,
}

fn snippets(origin: &str) -> Snippets {
    Snippets {
        curl: format!("# Sign in: exchange the provider's ID token for FullRevenue tokens (your public SDK key, never a secret key)\ncurl -X POST {origin}/v1/auth/login \\\n  -H \"Authorization: Bearer <public SDK key>\" -H \"Content-Type: application/json\" \\\n  -d '{{\"method\":\"firebase\",\"id_token\":\"<Firebase ID token>\",\"link_to_id\":\"<current anonymous app user id>\"}}'\n\n# Read what the signed-in user has\ncurl {origin}/v1/customer -H \"Authorization: Bearer <access_token>\"\ncurl {origin}/v1/customer/attributes -H \"Authorization: Bearer <access_token>\"\ncurl {origin}/v1/customer/virtual_currencies -H \"Authorization: Bearer <access_token>\""),
        swift: format!("// Firebase Auth → FullRevenue (no backend). Docs: {DOCS}\nlet idToken = try await Auth.auth().currentUser!.getIDToken()\nvar req = URLRequest(url: URL(string: \"{origin}/v1/auth/login\")!)\nreq.httpMethod = \"POST\"\nreq.setValue(\"Bearer \\(publicSDKKey)\", forHTTPHeaderField: \"Authorization\")\nreq.setValue(\"application/json\", forHTTPHeaderField: \"Content-Type\")\nreq.httpBody = try JSONEncoder().encode([\"method\": \"firebase\", \"id_token\": idToken, \"link_to_id\": Purchases.shared.appUserID])\nlet (data, _) = try await URLSession.shared.data(for: req)\nlet tokens = try JSONDecoder().decode(Tokens.self, from: data)   // access_token, refresh_token, id_token, expires_in"),
        kotlin: format!("// Firebase Auth → FullRevenue (no backend). Docs: {DOCS}\nval idToken = Firebase.auth.currentUser!!.getIdToken(false).await().token!!\nval body = JSONObject(mapOf(\"method\" to \"firebase\", \"id_token\" to idToken, \"link_to_id\" to Purchases.sharedInstance.appUserID))\nval request = Request.Builder().url(\"{origin}/v1/auth/login\")\n  .header(\"Authorization\", \"Bearer $publicSdkKey\")\n  .post(body.toString().toRequestBody(\"application/json\".toMediaType())).build()\nval tokens = JSONObject(client.newCall(request).execute().body!!.string())   // access_token, refresh_token, id_token"),
        js: format!("// Any OpenID Connect provider → FullRevenue (no backend). Docs: {DOCS}\nconst res = await fetch(\"{origin}/v1/auth/login\", {{\n  method: \"POST\",\n  headers: {{ Authorization: `Bearer ${{PUBLIC_SDK_KEY}}`, \"Content-Type\": \"application/json\" }},\n  body: JSON.stringify({{ method: \"oidc\", id_token: await getIdToken() }}),\n}});\nconst {{ access_token, refresh_token }} = await res.json();\nconst customer = await (await fetch(\"{origin}/v1/customer\", {{ headers: {{ Authorization: `Bearer ${{access_token}}` }} }})).json();"),
    }
}
