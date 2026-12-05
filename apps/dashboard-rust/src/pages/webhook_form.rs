//! Webhook new/edit forms, ported from `WebhookNew`, `WebhookEdit` and `WebhookForm` in
//! `apps/dashboard/src/pages/setup/Webhooks.tsx`: endpoint fields, environment/app/event selection,
//! the one-time signing-secret dialog, save/cancel and validation.

use leptos::prelude::*;
use leptos_router::hooks::{use_navigate, use_params_map};
use leptos_router::NavigateOptions;
use wasm_bindgen_futures::spawn_local;

use crate::api;
use crate::components::icons::Icon;
use crate::components::ui::{Dialog, Field, PageHead};
use crate::pages::lifecycle_ui::Segmented;
use crate::pages::settings_bits::CodeBlock;
use crate::pages::setup_ui::Check;
use crate::pages::shell::Shell;
use crate::pages::webhooks_lib::{self, AppLite, Webhook};

const EVENT_TYPES: [(&str, &str); 31] = [
    ("initial_purchase", "A new subscription starts, including free trials."),
    ("renewal", "A subscription renews, or a trial converts to paid."),
    ("cancellation", "Auto-renew is turned off, or a purchase is refunded."),
    ("uncancellation", "Auto-renew is turned back on before the subscription ends."),
    ("non_renewing_purchase", "A one-time purchase or consumable."),
    ("expiration", "Access ends."),
    ("billing_issue", "A renewal payment fails."),
    ("product_change", "An upgrade, downgrade or crossgrade."),
    ("subscription_paused", "A Google Play subscription is paused."),
    ("subscription_extended", "The store pushes the expiry date out."),
    ("refund_reversed", "Apple reverses a refund."),
    ("transfer", "Purchases move to another app user ID."),
    ("invoice_issuance", "An invoice is issued for a web subscription."),
    ("temporary_entitlement_grant", "Temporary access while a store is down."),
    ("virtual_currency_transaction", "An in-app currency balance changes."),
    ("experiment_enrollment", "A customer joins an experiment."),
    ("purchase_redeemed", "A web purchase is redeemed in the app."),
    ("subscriber_alias", "Two app user IDs are merged (older projects)."),
    ("price_increase_consent_required", "A price increase needs the customer's consent."),
    ("price_increase_consent_approved", "The customer accepts a price increase."),
    ("test", "Sent by the Send test event button (always delivered)."),
    ("funnel_viewed", "A visitor opens a web funnel (FullRevenue; only when selected)."),
    ("funnel_step_completed", "A visitor completes a funnel step (FullRevenue; only when selected)."),
    ("funnel_purchase", "A visitor buys through a web funnel (FullRevenue; only when selected)."),
    ("paywall_impression", "A paywall is shown to a customer (only when selected)."),
    ("paywall_close", "The customer closes a paywall (only when selected)."),
    ("paywall_cancel", "The customer dismisses the store's payment sheet on a paywall (only when selected)."),
    ("paywall_exit_offer", "An exit offer is shown on a paywall (only when selected)."),
    ("paywall_component_interacted", "The customer changes a paywall control: a tab, package, button or sheet (only when selected)."),
    ("paywall_purchase_initiated", "The customer taps buy on a paywall (only when selected)."),
    ("paywall_purchase_error", "A purchase started on a paywall fails (only when selected)."),
];

const VERIFY: &str = r#"import crypto from "node:crypto";

// Express: app.post("/fullrevenue", express.raw({ type: "application/json" }), handler)
function verify(rawBody, header, secret) {
  const { t, v1 } = Object.fromEntries(header.split(",").map((p) => p.split("=")));
  const expected = crypto.createHmac("sha256", secret).update(`${t}.${rawBody}`).digest("hex");
  const fresh = Math.abs(Date.now() / 1000 - Number(t)) < 300;
  return fresh && crypto.timingSafeEqual(Buffer.from(expected), Buffer.from(v1));
}
// verify(req.body.toString(), req.get("X-RevenueCat-Webhook-Signature"), process.env.WEBHOOK_SECRET)"#;

fn crumb(project: &str, last: &str) -> AnyView {
    view! {
        <>
            <a href=format!("/projects/{project}/integrations")>"Integrations"</a>
            <span>"/"</span>
            <a href=format!("/projects/{project}/integrations/webhooks")>"Webhooks"</a>
            <span>"/"</span>
            <b>{last.to_string()}</b>
        </>
    }
    .into_any()
}

#[component]
pub fn WebhookNewPage() -> impl IntoView {
    let params = use_params_map();
    let project = move || params.read().get("id").unwrap_or_default();
    let project_for_shell = project();
    let crumbs = crumb(&project_for_shell, "New");
    view! {
        <Shell title="New webhook" project_id=project_for_shell crumbs=crumbs>
            <div class="page narrow">
                <PageHead title="New webhook" sub="FullRevenue posts each purchase event to your URL within seconds. Failed deliveries retry after 5, 10, 20, 40 and 80 minutes." />
                <WebhookForm project_id=project() hook=None />
            </div>
        </Shell>
    }
}

#[component]
pub fn WebhookEditPage() -> impl IntoView {
    let params = use_params_map();
    let project = move || params.read().get("id").unwrap_or_default();
    let webhook_id = move || params.read().get("webhook_id").unwrap_or_default();
    let project_for_shell = project();
    let project_for_form = project_for_shell.clone();
    let hook = RwSignal::new(None::<Webhook>);
    let error = RwSignal::new(None::<String>);
    Effect::new(move |_| {
        let project = project();
        let id = webhook_id();
        if project.is_empty() || id.is_empty() {
            return;
        }
        spawn_local(async move {
            match webhooks_lib::webhook(&project, &id).await {
                Ok(answer) => hook.set(Some(answer)),
                Err(failure) => error.set(Some(failure.message)),
            }
        });
    });
    let crumbs = crumb(&project_for_shell, "Edit");
    view! {
        <Shell title="Edit webhook" project_id=project_for_shell crumbs=crumbs>
            <div class="page narrow">
                {move || hook.get().map(|hook| view! {
                    <PageHead title=format!("Edit {}", hook.name) sub="" />
                }).unwrap_or_else(|| view! {
                    <PageHead title="Edit webhook" sub="" />
                })}
                {move || error.get().map(|message| view! { <div class="banner err" role="alert">{message}</div> })}
                {move || hook.get().is_none().then(|| view! { <div class="panel pb subtle">"Loading…"</div> })}
                {move || hook.get().map(|hook| view! {
                    <WebhookForm project_id=project_for_form.clone() hook=Some(hook) />
                })}
            </div>
        </Shell>
    }
}

#[component]
fn WebhookForm(project_id: String, hook: Option<Webhook>) -> impl IntoView {
    let navigate = use_navigate();
    let startup = hook.clone();
    let editing = startup.is_some();
    let name = RwSignal::new(
        hook.as_ref()
            .map(|hook| hook.name.clone())
            .unwrap_or_default(),
    );
    let url = RwSignal::new(
        hook.as_ref()
            .map(|hook| hook.url.clone())
            .unwrap_or_default(),
    );
    let auth = RwSignal::new(String::new());
    let show_auth = RwSignal::new(false);
    let clear_auth = RwSignal::new(false);
    let env = RwSignal::new(
        hook.as_ref()
            .and_then(|hook| hook.environment.clone())
            .unwrap_or_else(|| "both".to_string()),
    );
    let app_id = RwSignal::new(
        hook.as_ref()
            .and_then(|hook| hook.app_id.clone())
            .unwrap_or_default(),
    );
    let mode = RwSignal::new(
        if hook
            .as_ref()
            .map(|hook| !hook.event_types.is_empty())
            .unwrap_or(false)
        {
            "some"
        } else {
            "all"
        }
        .to_string(),
    );
    let types = RwSignal::new(
        hook.as_ref()
            .map(|hook| hook.event_types.clone())
            .unwrap_or_default(),
    );
    let errors = RwSignal::new(std::collections::HashMap::<String, String>::new());
    let busy = RwSignal::new(false);
    let secret = RwSignal::new(None::<(String, String)>);
    let apps = RwSignal::new(Vec::<AppLite>::new());
    let project_for_load = project_id.clone();
    Effect::new(move |_| {
        let project = project_for_load.clone();
        spawn_local(async move {
            if let Ok(list) = webhooks_lib::apps(&project).await {
                apps.set(list);
            }
        });
    });
    let project_for_secret = project_id.clone();
    let project_for_save = project_id.clone();
    let navigate_for_save = navigate.clone();
    let startup_for_save = startup.clone();
    let save = std::rc::Rc::new(move || {
        if busy.get_untracked() {
            return;
        }
        let name_value = name.get_untracked().trim().to_string();
        let url_value = url.get_untracked().trim().to_string();
        let mut map = std::collections::HashMap::new();
        if name_value.is_empty() {
            map.insert(
                "name".to_string(),
                "Name the webhook, for example Backend production.".to_string(),
            );
        }
        let parsed = web_sys::Url::new(&url_value).ok();
        let valid = parsed
            .as_ref()
            .map(|url| matches!(url.protocol().as_str(), "http:" | "https:"))
            .unwrap_or(false);
        if !valid {
            map.insert(
                "url".to_string(),
                "Enter the full URL of your endpoint, starting with https://.".to_string(),
            );
        }
        if mode.get_untracked() == "some" && types.get_untracked().is_empty() {
            map.insert(
                "types".to_string(),
                "Pick at least one event, or choose All events.".to_string(),
            );
        }
        errors.set(map.clone());
        if !map.is_empty() {
            let focus = ["name", "url", "types"]
                .iter()
                .find(|key| map.contains_key(**key))
                .copied()
                .unwrap_or("name");
            if let Some(element) = web_sys::window()
                .and_then(|window| window.document())
                .and_then(|document| document.get_element_by_id(&format!("wh-{focus}")))
            {
                if let Ok(element) = wasm_bindgen::JsCast::dyn_into::<web_sys::HtmlElement>(element)
                {
                    let _ = element.focus();
                }
            }
            return;
        }
        busy.set(true);
        let project = project_for_save.clone();
        let navigate = navigate_for_save.clone();
        let hook = startup_for_save.clone();
        let auth_value = auth.get_untracked();
        let clear_value = clear_auth.get_untracked();
        let environment = env.get_untracked();
        let app = app_id.get_untracked();
        let mode_value = mode.get_untracked();
        let types_value = types.get_untracked();
        spawn_local(async move {
            let mut json = serde_json::json!({
                "name": name_value,
                "url": url_value,
                "environment": if environment == "both" { serde_json::Value::Null } else { serde_json::json!(environment) },
                "app_id": if app.is_empty() { serde_json::Value::Null } else { serde_json::json!(app) },
                "event_types": if mode_value == "all" { Vec::<String>::new() } else { types_value },
            });
            if !auth_value.trim().is_empty() {
                json["authorization_header"] = serde_json::json!(auth_value.trim());
            } else if clear_value {
                json["authorization_header"] = serde_json::Value::Null;
            }
            let path = match &hook {
                Some(hook) => format!("/v2/projects/{project}/integrations/webhooks/{}", hook.id),
                None => format!("/v2/projects/{project}/integrations/webhooks"),
            };
            match api::post::<Webhook, _>(&path, &json).await {
                Ok(saved) => {
                    if hook.is_none() {
                        if let Some(value) = saved.signing_secret.clone() {
                            secret.set(Some((saved.id.clone(), value)));
                        } else {
                            navigate(
                                &format!("/projects/{project}/integrations/webhooks/{}", saved.id),
                                NavigateOptions::default(),
                            );
                        }
                    } else {
                        navigate(
                            &format!("/projects/{project}/integrations/webhooks/{}", saved.id),
                            NavigateOptions::default(),
                        );
                    }
                }
                Err(failure) => {
                    errors.update(|errors| {
                        errors.insert("form".to_string(), failure.message);
                    });
                    busy.set(false);
                }
            }
        });
    });
    let save_button = save.clone();
    let insecure = move || {
        let value = url.get().trim().to_lowercase();
        value.starts_with("http://")
            && !value.starts_with("http://localhost")
            && !value.starts_with("http://127.0.0.1")
            && !value.starts_with("http://[::1]")
    };
    let project_for_cancel = project_id.clone();
    let cancel = match &startup {
        Some(hook) => format!(
            "/projects/{project_for_cancel}/integrations/webhooks/{}",
            hook.id
        ),
        None => format!("/projects/{project_for_cancel}/integrations/webhooks"),
    };
    let title = if startup.is_some() {
        "Save changes"
    } else {
        "Add webhook"
    };
    let project_for_auth = project_id.clone();
    let _ = project_for_auth;
    let groups = [
        ("Purchase events", "", EVENT_TYPES.iter().filter(|(kind, _)| !kind.starts_with("funnel_") && !kind.starts_with("paywall_")).copied().collect::<Vec<_>>()),
        ("Web funnel events", "FullRevenue's own types, sent only when selected.", EVENT_TYPES.iter().filter(|(kind, _)| kind.starts_with("funnel_")).copied().collect::<Vec<_>>()),
        ("Paywall events", "What customers do on paywalls the SDK shows. Sent only when selected, with no revenue.", EVENT_TYPES.iter().filter(|(kind, _)| kind.starts_with("paywall_")).copied().collect::<Vec<_>>()),
    ];
    let groups = std::sync::Arc::new(groups);
    let all_selectable = EVENT_TYPES
        .iter()
        .filter(|(kind, _)| !kind.starts_with("paywall_"))
        .map(|(kind, _)| kind.to_string())
        .collect::<Vec<_>>();
    view! {
        <form class="stack" on:submit=move |event: web_sys::SubmitEvent| { event.prevent_default(); (*save_button)(); } novalidate>
            <section class="panel">
                <div class="ph"><b>"Endpoint"</b></div>
                <div class="pb stack">
                    <Field label="Name" html_for="wh-name".to_string() error_view=view! { {move || errors.get().get("name").cloned().map(|message| view! { <span class="err" role="alert">{message}</span> })} }.into_any()>
                        <input id="wh-name" class="input" maxlength="255" placeholder="Backend production" prop:value=move || name.get() on:input=move |event| name.set(event_target_value(&event)) aria-invalid=move || errors.get().contains_key("name").to_string() />
                    </Field>
                    <Field label="Webhook URL" html_for="wh-url".to_string() error_view=view! { {move || errors.get().get("url").cloned().map(|message| view! { <span class="err" role="alert">{message}</span> })} }.into_any() hint={if insecure() { "Plain http is fine for testing, but use https in production: event data includes customer IDs and prices.".to_string() } else { "FullRevenue sends a POST with the event as JSON. Answer with HTTP 200 within 60 seconds.".to_string() }}>
                        <input id="wh-url" class="input mono" inputmode="url" placeholder="https://api.example.com/webhooks/fullrevenue" prop:value=move || url.get() on:input=move |event| url.set(event_target_value(&event)) aria-invalid=move || errors.get().contains_key("url").to_string() />
                    </Field>
                    <Field label="Authorization header value" html_for="wh-auth".to_string() hint={if editing { "Leave empty to keep the value that is saved, if any.".to_string() } else { "Optional. Sent as the Authorization header on every request, for example Bearer <token>.".to_string() }}>
                        <div class="hrow" style="flex-wrap: nowrap">
                            <input id="wh-auth" class="input mono" type=move || if show_auth.get() { "text" } else { "password" } autocomplete="off" placeholder=if editing { "Unchanged" } else { "Bearer my-webhook-token" } prop:value=move || auth.get() on:input=move |event| auth.set(event_target_value(&event)) />
                            <button type="button" class="ib" aria-label=move || if show_auth.get() { "Hide value" } else { "Show value" } aria-pressed=move || show_auth.get().to_string() on:click=move |_| show_auth.update(|value| *value = !*value)>{move || if show_auth.get() { view! { <Icon name="eyeoff" /> }.into_any() } else { view! { <Icon name="eye" /> }.into_any() }}</button>
                        </div>
                    </Field>
                    {editing.then(|| view! {
                        <Check checked=clear_auth.get_untracked() disabled=!auth.get_untracked().trim().is_empty() label="Remove the saved Authorization header".to_string() on_change=Callback::new(move |value| clear_auth.set(value)) />
                    })}
                </div>
            </section>
            <section class="panel">
                <div class="ph"><b>"Which events"</b></div>
                <div class="pb stack">
                    <div class="field">
                        <span class="flabel" id="wh-env-l">"Environment"</span>
                        <Segmented label="Environment".to_string() value=Signal::derive(move || env.get()) options=vec![("both".to_string(),"Both".to_string()),("production".to_string(),"Production".to_string()),("sandbox".to_string(),"Sandbox".to_string())] on_change=Callback::new(move |value| env.set(value)) />
                        <span class="hint">"Sandbox events come from TestFlight, Xcode, Google Play license testers and the Test Store."</span>
                    </div>
                    <Field label="App" html_for="wh-app".to_string() hint="Send events from every app in the project, or from one app only.".to_string()>
                        <select id="wh-app" class="select" prop:value=move || app_id.get() on:change=move |event| app_id.set(event_target_value(&event))>
                            <option value="">"All apps"</option>
                            {apps.get().into_iter().map(|app| view! { <option value=app.id.clone()>{app.name.clone()}</option> }).collect_view()}
                        </select>
                    </Field>
                    <div class="field">
                        <span class="flabel">"Event types"</span>
                        <Segmented label="Event types".to_string() value=Signal::derive(move || mode.get()) options=vec![("all".to_string(),"All events".to_string()),("some".to_string(),"Only selected events".to_string())] on_change=Callback::new(move |value| mode.set(value)) />
                    </div>
                    {move || (mode.get() == "some").then(|| {
                        let selected = types.get();
                        view! {
                            <fieldset class="stack tight" id="wh-types" tabindex="-1" style="border: 0; padding: 0; margin: 0">
                                <legend class="sr">"Event types to send"</legend>
                                <div class="hrow">
                                    <button type="button" class="btn btn-ghost" title="Every type except paywall events, which you pick one by one" on:click={
                                        let all = all_selectable.clone();
                                        move |_| types.update(|types| { for kind in &all { if !types.contains(kind) { types.push(kind.clone()); } } })
                                    }>"Select all"</button>
                                    <button type="button" class="btn btn-ghost" on:click=move |_| types.set(Vec::new())>"Clear"</button>
                                    <span class="subtle mono">{selected.len()}" of "{EVENT_TYPES.len()}</span>
                                </div>
                                {groups.iter().map(|(title, sub, list)| {
                                    let list = list.clone();
                                    view! {
                                        <div class="stack tight" role="group" aria-label=*title>
                                            <span class="flabel">{*title}</span>
                                            {(!sub.is_empty()).then(|| view! { <span class="hint">{*sub}</span> })}
                                            <div class="cols">{list.iter().map(|(kind, text)| {
                                                let kind = kind.to_string();
                                                let checked = selected.iter().any(|selected| selected == &kind);
                                                let kind_for_change = kind.clone();
                                                view! {
                                                    <label class="check">
                                                        <input type="checkbox" prop:checked=checked on:change=move |event| {
                                                            let value = event_target_checked(&event);
                                                            types.update(|types| {
                                                                if value { if !types.contains(&kind_for_change) { types.push(kind_for_change.clone()); } }
                                                                else { types.retain(|selected| selected != &kind_for_change); }
                                                            });
                                                        } />
                                                        <span><b><span class="mono">{kind.to_uppercase()}</span></b><small>{*text}</small></span>
                                                    </label>
                                                }
                                            }).collect_view()}</div>
                                        </div>
                                    }
                                }).collect_view()}
                                {errors.get().get("types").map(|message| view! { <span class="form-err" role="alert">{message.clone()}</span> })}
                            </fieldset>
                        }
                    })}
                </div>
            </section>
            {move || errors.get().get("form").map(|message| view! { <div class="banner err" role="alert">{message.clone()}</div> })}
            <div class="hrow">
                <button type="submit" class="btn btn-dark" disabled=move || busy.get()>{move || if busy.get() { "Saving…".to_string() } else { title.to_string() }}</button>
                <a class="btn btn-line" href=cancel.clone()>"Cancel"</a>
            </div>
            {move || secret.get().map(|(id, value)| {
                let project = project_for_secret.clone();
                let footer = view! {
                    <button type="button" class="btn btn-dark" on:click={
                        let project = project.clone();
                        let id = id.clone();
                        move |_| { if let Some(window) = web_sys::window() { let _ = window.location().set_href(&format!("/projects/{project}/integrations/webhooks/{id}")); } }
                    }>"I have copied it"</button>
                }.into_any();
                let close_project = project.clone();
                let close_id = id.clone();
                view! {
                    <Dialog
                        title="Copy the signing secret now".to_string()
                        footer=footer
                        on_close=Callback::new(move |_| { if let Some(window) = web_sys::window() { let _ = window.location().set_href(&format!("/projects/{close_project}/integrations/webhooks/{close_id}")); } })
                    >
                        <div class="banner warn">"This is the only time the secret is shown. Store it with your server's secrets."</div>
                        <CodeBlock label="Signing secret".to_string() code=value.clone() />
                        <p class="section-sub">"Every request carries "<span class="mono">"X-RevenueCat-Webhook-Signature: t=…,v1=…"</span>", an HMAC-SHA256 of "<span class="mono">"t.body"</span>" with this secret. Handlers written for RevenueCat's signature work unchanged. To check it yourself:"</p>
                        <CodeBlock label="Node.js".to_string() code=VERIFY.to_string() />
                    </Dialog>
                }
            })}
        </form>
    }
}
