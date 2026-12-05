//! One partner integration (/projects/:id/integrations/:type), ported from
//! `apps/dashboard/src/pages/setup/PartnerIntegration.tsx`: the catalogue-driven connection
//! form, event settings, the delivery log and drawer, Send test event and Disconnect.

use std::collections::HashMap;

use leptos::prelude::*;
use leptos_router::hooks::{use_navigate, use_params_map};
use leptos_router::NavigateOptions;
use wasm_bindgen_futures::spawn_local;

use crate::api;
use crate::components::icons::Icon;
use crate::components::ui::{Dialog, Menu, MenuItem, Tag};
use crate::fmt;
use crate::pages::integrations_lib::{
    self, Integration, IntegrationDelivery, IntegrationField, IntegrationType,
};
use crate::pages::lifecycle_ui::Segmented;
use crate::pages::partner_events;
use crate::pages::settings_bits::{CodeBlock, StatusLine};
use crate::pages::settings_ui::{ConfirmDialog, Switch};
use crate::pages::setup_ui::{Check, Disclosure, KeyValue};
use crate::pages::shell::Shell;

fn short_id(id: &str) -> String {
    let head = id.chars().take(8).collect::<String>();
    format!("{head}…")
}

fn event_tone(event: &str) -> &'static str {
    match event.to_uppercase().as_str() {
        "INITIAL_PURCHASE" | "NON_RENEWING_PURCHASE" => "gold",
        "RENEWAL" | "UNCANCELLATION" | "SUBSCRIPTION_EXTENDED" | "REFUND_REVERSED" => "up",
        "PRODUCT_CHANGE" | "TRANSFER" => "info",
        "CANCELLATION" | "EXPIRATION" | "SUBSCRIPTION_PAUSED" | "TEST" => "muted",
        "BILLING_ISSUE" => "down",
        _ => "muted",
    }
}

fn delivery_tone(status: &str) -> &'static str {
    match status {
        "delivered" => "up",
        "pending" => "info",
        "failed" => "down",
        "held" => "gold",
        _ => "muted",
    }
}

fn field_applies(
    spec: &IntegrationType,
    field: &IntegrationField,
    values: &HashMap<String, serde_json::Value>,
) -> bool {
    let Some(when) = &field.when else {
        return true;
    };
    let dependency = spec
        .fields
        .iter()
        .find(|candidate| candidate.key == when.key);
    let current = values.get(&when.key);
    let value = match current {
        None | Some(serde_json::Value::Null) => dependency
            .and_then(|dependency| dependency.options.first())
            .map(|option| option.value.clone())
            .unwrap_or_default(),
        Some(serde_json::Value::String(text)) if text.is_empty() => dependency
            .and_then(|dependency| dependency.options.first())
            .map(|option| option.value.clone())
            .unwrap_or_default(),
        Some(serde_json::Value::String(text)) => text.clone(),
        Some(other) => other.as_str().unwrap_or_default().to_string(),
    };
    value == when.value
}

fn string_setting(values: &HashMap<String, serde_json::Value>, key: &str) -> String {
    values
        .get(key)
        .and_then(|value| value.as_str())
        .unwrap_or_default()
        .to_string()
}

#[component]
pub fn PartnerIntegrationPage() -> impl IntoView {
    let params = use_params_map();
    let location = leptos_router::hooks::use_location();
    let project = move || params.read().get("id").unwrap_or_default();
    let kind = move || params.read().get("type").unwrap_or_default();
    let wanted = move || {
        let search = location.search.get();
        search.trim_start_matches('?').split('&').find_map(|pair| {
            let (key, value) = pair.split_once('=')?;
            (key == "id").then(|| value.to_string())
        })
    };
    view! { <PartnerIntegration project_id=Signal::derive(project) kind=Signal::derive(kind) wanted=Signal::derive(wanted) /> }
}

#[component]
fn PartnerIntegration(
    project_id: Signal<String>,
    kind: Signal<String>,
    wanted: Signal<Option<String>>,
) -> impl IntoView {
    let catalog = RwSignal::new(None::<Vec<IntegrationType>>);
    let partners = RwSignal::new(None::<Vec<Integration>>);
    let apps = RwSignal::new(Vec::<crate::pages::webhooks_lib::AppLite>::new());
    let reload = RwSignal::new(0_u32);
    let testing = RwSignal::new(false);
    let deleting = RwSignal::new(false);
    let navigate = use_navigate();

    Effect::new(move |_| {
        let _ = reload.get();
        let project = project_id.get();
        if project.is_empty() {
            return;
        }
        let catalog_project = project.clone();
        spawn_local(async move {
            if let Ok(items) = integrations_lib::types(&catalog_project).await {
                catalog.set(Some(items));
            }
        });
        let partners_project = project.clone();
        spawn_local(async move {
            if let Ok(items) = integrations_lib::partners(&partners_project).await {
                partners.set(Some(items));
            }
        });
        let apps_project = project;
        spawn_local(async move {
            if let Ok(items) = integrations_lib::apps(&apps_project).await {
                apps.set(items);
            }
        });
    });

    let project_for_shell = project_id.get_untracked();
    let project_for_view = project_id;
    let project_for_crumbs = project_id.get_untracked();
    let kind_for_crumbs = kind;
    let crumbs = view! {
        <>
            <a href=format!("/projects/{project_for_crumbs}/integrations")>"Integrations"</a>
            <span>"/"</span>
            <b>{move || {
                let slug = kind_for_crumbs.get();
                catalog.get().and_then(|specs| specs.into_iter().find(|spec| spec.kind == slug)).map(|spec| spec.name).unwrap_or(slug)
            }}</b>
        </>
    }.into_any();
    view! {
        <Shell title="Integration" project_id=project_for_shell crumbs=crumbs>
            <div class="page narrow">
                {move || {
                    let slug = kind.get();
                    let specs = catalog.get();
                    let list = partners.get();
                    if specs.is_none() || list.is_none() {
                        return view! { <div class="panel pb subtle">"Loading…"</div> }.into_any();
                    }
                    let specs = specs.unwrap_or_default();
                    let list = list.unwrap_or_default();
                    let spec = specs.into_iter().find(|spec| spec.kind == slug);
                    let Some(spec) = spec else {
                        return view! {
                            <div class="empty">
                                <h3>"No integration called "{slug.clone()}</h3>
                                <a class="btn btn-line" href=format!("/projects/{}/integrations", project_for_view.get_untracked())>"Back to integrations"</a>
                            </div>
                        }.into_any();
                    };
                    let wanted = wanted.get();
                    let current = list.iter().find(|integration| integration.kind == slug && wanted.as_deref() == Some(integration.id.as_str()))
                        .or_else(|| list.iter().find(|integration| integration.kind == slug)).cloned();
                    let project = project_for_view.get_untracked();
                    let spec_name = spec.name.clone();
                    let spec_description = spec.description.clone();
                    let spec_for_banner = spec.clone();
                    let spec_for_form = spec.clone();
                    let current_for_actions = current.clone();
                    let current_for_banner = current.clone();
                    let current_for_status = current.clone();
                    let current_for_form = current.clone();
                    let current_for_deliveries = current.clone();
                    let current_for_testing = current.clone();
                    let current_for_deleting = current.clone();

                    view! {
                        <>
                            <div class="head">
                                <div>
                                    <h1>{spec_name.clone()}</h1>
                                    <p>{spec_description.clone()}</p>
                                </div>
                                {current_for_actions.as_ref().map(|integration| {
                                    let enabled = integration.enabled;
                                    let connection = spec_for_banner.connection;
                                    view! {
                                        <div class="actions">
                                            {(!connection).then(|| view! {
                                                <button type="button" class="btn btn-dark" disabled=!enabled title=if enabled { "" } else { "Turn the integration on to send a test event" } on:click=move |_| testing.set(true)><Icon name="send" />"Send test event"</button>
                                            })}
                                            <Menu label="More actions".to_string() items=vec![
                                                MenuItem { danger: true, ..MenuItem::action("Disconnect", "trash", Callback::new(move |_| deleting.set(true))) },
                                            ] />
                                        </div>
                                    }
                                })}
                            </div>
                            {move || current_for_banner.as_ref().filter(|integration| !integration.enabled).map(|_| view! {
                                <div class="banner" role="status">{spec_for_banner.name.clone()}" is off. New events are not queued; failed deliveries wait until you turn it back on."</div>
                            })}
                            {current_for_status.as_ref().map(|integration| {
                                let integration = integration.clone();
                                let toggle_project = project.clone();
                                let toggle_id = integration.id.clone();
                                let toggling = RwSignal::new(false);
                                let toggle = Callback::new(move |enabled: bool| {
                                    if toggling.get_untracked() {
                                        return;
                                    }
                                    toggling.set(true);
                                    let project = toggle_project.clone();
                                    let id = toggle_id.clone();
                                    spawn_local(async move {
                                        let body = serde_json::json!({ "enabled": enabled });
                                        let _ = api::post::<Integration, _>(&format!("/v2/projects/{project}/integrations/partners/{id}"), &body).await;
                                        toggling.set(false);
                                        reload.update(|value| *value += 1);
                                    });
                                });
                                let rows = vec![
                                    ("Deliveries".to_string(), view! {
                                        <span class="hrow"><Switch checked=Signal::derive(move || integration.enabled) label=if integration.enabled { "On".to_string() } else { "Off".to_string() } on_click=toggle /></span>
                                    }.into_any()),
                                    ("Status".to_string(), status_line(&integration)),
                                    ("Integration ID".to_string(), view! { <span class="mono">{integration.id.clone()}</span> }.into_any()),
                                ];
                                view! { <KeyValue rows=rows /> }
                            })}
                            {(spec.api.as_deref() == Some("webhook")).then(|| view! {
                                <div class="banner" role="status">{spec.name.clone()}" publishes no event API of its own. FullRevenue posts RevenueCat's webhook body to the URL "{spec.name.clone()}" gives you, which is how "{spec.name.clone()}" connects to RevenueCat too."</div>
                            })}
                            <IntegrationForm
                                project_id=project.clone()
                                spec=spec_for_form
                                current=current_for_form
                                apps=apps.get()
                                on_saved=Callback::new(move |_| reload.update(|value| *value += 1))
                            />
                            {current_for_deliveries.filter(|_| !spec.connection).map(|integration| view! {
                                <Deliveries project_id=project.clone() integration=integration />
                            })}
                            {testing.get().then(|| current_for_testing.clone().map(|integration| view! {
                                <TestDialog
                                    project_id=project.clone()
                                    integration=integration
                                    name=spec_name.clone()
                                    on_close=Callback::new(move |_| testing.set(false))
                                    on_sent=Callback::new(move |_| {
                                        testing.set(false);
                                        reload.update(|value| *value += 1);
                                    })
                                />
                            }))}
                            {deleting.get().then(|| current_for_deleting.clone().map(|integration| {
                                let project = project.clone();
                                let name = spec_name.clone();
                                let navigate = navigate.clone();
                                let path = format!("/projects/{project}/integrations");
                                let id = integration.id.clone();
                                let confirm = Callback::new(move |()| {
                                    let project = project.clone();
                                    let id = id.clone();
                                    let navigate = navigate.clone();
                                    let path = path.clone();
                                    spawn_local(async move {
                                        let _ = api::delete::<serde_json::Value>(&format!("/v2/projects/{project}/integrations/partners/{id}")).await;
                                        navigate(&path, NavigateOptions::default());
                                    });
                                    deleting.set(false);
                                });
                                view! {
                                    <ConfirmDialog
                                        title=format!("Disconnect {name}?")
                                        confirm_label="Disconnect".to_string()
                                        danger=true
                                        on_confirm=confirm
                                        on_close=Callback::new(move |_| deleting.set(false))
                                    >
                                        <p>"FullRevenue stops sending events to "{name.clone()}" and deletes the saved keys and the delivery log. This cannot be undone."</p>
                                    </ConfirmDialog>
                                }
                            }))}
                        </>
                    }.into_any()
                }}
            </div>
        </Shell>
    }
}

fn status_line(integration: &Integration) -> AnyView {
    if integration.status.consecutive_failures > 0.0 {
        let error = integration.status.last_error.clone().unwrap_or_default();
        view! { <StatusLine tone="down">"Failing · "{error}</StatusLine> }.into_any()
    } else if let Some(delivered) = integration.status.last_delivered_at {
        view! { <StatusLine tone="up">"Delivered "{fmt::ago(delivered, js_sys::Date::now())}</StatusLine> }.into_any()
    } else {
        view! { <StatusLine tone="muted">"Nothing sent yet"</StatusLine> }.into_any()
    }
}

#[component]
fn IntegrationForm(
    project_id: String,
    spec: IntegrationType,
    current: Option<Integration>,
    apps: Vec<crate::pages::webhooks_lib::AppLite>,
    on_saved: Callback<()>,
) -> impl IntoView {
    let initial_values = current
        .as_ref()
        .map(|integration| integration.settings.clone())
        .unwrap_or_default();
    let values = RwSignal::new(initial_values);
    let secrets = RwSignal::new(HashMap::<String, String>::new());
    let clear = RwSignal::new(HashMap::<String, bool>::new());
    let revision = RwSignal::new(0_u32);
    let environment = RwSignal::new(match &current {
        Some(integration) => integration
            .environment
            .clone()
            .unwrap_or_else(|| "both".to_string()),
        None => spec
            .default_environment
            .clone()
            .unwrap_or_else(|| "both".to_string()),
    });
    let app_id = RwSignal::new(
        current
            .as_ref()
            .and_then(|integration| integration.app_id.clone())
            .unwrap_or_default(),
    );
    let names = RwSignal::new(
        current
            .as_ref()
            .map(|integration| integration.event_names.clone())
            .unwrap_or_default(),
    );
    let paywall = RwSignal::new(
        current
            .as_ref()
            .map(|integration| {
                integration
                    .event_types
                    .iter()
                    .filter(|kind| partner_events::is_paywall(kind))
                    .cloned()
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default(),
    );
    let error = RwSignal::new(None::<(Option<String>, String)>);
    let busy = RwSignal::new(false);

    let current_for_submit = current.clone();
    let spec_for_submit = spec.clone();
    let project_for_submit = project_id.clone();
    let submit = std::rc::Rc::new(move || {
        if busy.get_untracked() {
            return;
        }
        let spec = spec_for_submit.clone();
        let current = current_for_submit.clone();
        let project = project_for_submit.clone();
        busy.set(true);
        error.set(None);
        let mut settings = serde_json::Map::new();
        let values_now = values.get_untracked();
        let secrets_now = secrets.get_untracked();
        let clear_now = clear.get_untracked();
        for field in &spec.fields {
            if field.kind == "secret" {
                let applies = field_applies(&spec, field, &values_now);
                let typed = secrets_now
                    .get(&field.key)
                    .map(|value| value.trim().to_string())
                    .filter(|value| !value.is_empty());
                if let Some(typed) = typed.filter(|_| applies) {
                    settings.insert(field.key.clone(), serde_json::json!(typed));
                } else if clear_now.get(&field.key).copied().unwrap_or(false) {
                    settings.insert(field.key.clone(), serde_json::Value::Null);
                } else {
                    let configured = current
                        .as_ref()
                        .and_then(|integration| integration.secrets.get(&field.key))
                        .map(|secret| secret.configured)
                        .unwrap_or(false);
                    if !configured && field.required && applies {
                        error.set(Some((
                            Some(format!("settings.{}", field.key)),
                            format!("{} is required.", field.label),
                        )));
                        busy.set(false);
                        return;
                    }
                }
                continue;
            }
            if let Some(value) = values_now.get(&field.key) {
                settings.insert(
                    field.key.clone(),
                    if value == "" {
                        serde_json::Value::Null
                    } else {
                        value.clone()
                    },
                );
            }
        }
        let mut body = serde_json::Map::new();
        body.insert("settings".to_string(), serde_json::Value::Object(settings));
        let env = environment.get_untracked();
        body.insert(
            "environment".to_string(),
            if env == "both" {
                serde_json::Value::Null
            } else {
                serde_json::json!(env)
            },
        );
        let app = app_id.get_untracked();
        body.insert(
            "app_id".to_string(),
            if app.is_empty() {
                serde_json::Value::Null
            } else {
                serde_json::json!(app)
            },
        );
        if spec.event_names {
            let names_now = names.get_untracked();
            let filtered = names_now
                .into_iter()
                .filter(|(_, value)| !value.trim().is_empty())
                .collect::<HashMap<_, _>>();
            body.insert("event_names".to_string(), serde_json::json!(filtered));
        }
        let steps = partner_events::events(&spec.kind).unwrap_or_default();
        let paywall_steps = steps
            .iter()
            .copied()
            .filter(|concept| partner_events::is_paywall(concept))
            .collect::<Vec<_>>();
        if !paywall_steps.is_empty() {
            let selected = paywall.get_untracked();
            let mut event_types = current
                .as_ref()
                .map(|integration| {
                    integration
                        .event_types
                        .iter()
                        .filter(|kind| !partner_events::is_paywall(kind))
                        .cloned()
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            event_types.extend(
                paywall_steps
                    .iter()
                    .filter(|concept| selected.iter().any(|kind| kind == *concept))
                    .map(|concept| concept.to_string()),
            );
            body.insert("event_types".to_string(), serde_json::json!(event_types));
        }
        let is_new = current.is_none();
        if is_new {
            body.insert("type".to_string(), serde_json::json!(spec.kind));
        }
        let path = match &current {
            Some(integration) => format!(
                "/v2/projects/{project}/integrations/partners/{}",
                integration.id
            ),
            None => format!("/v2/projects/{project}/integrations/partners"),
        };
        spawn_local(async move {
            match api::post::<Integration, _>(&path, &serde_json::Value::Object(body)).await {
                Ok(_) => on_saved.run(()),
                Err(failure) => {
                    let parameter = failure
                        .body
                        .get("param")
                        .and_then(|param| param.as_str())
                        .map(str::to_string);
                    error.set(Some((parameter, failure.message)));
                }
            }
            busy.set(false);
        });
    });
    let submit_form = submit.clone();
    let error_for_field = move |key: &str| -> Option<String> {
        error.get().and_then(|(parameter, message)| {
            let wanted = format!("settings.{key}");
            parameter
                .filter(|parameter| {
                    parameter == &wanted || parameter.starts_with(&format!("{wanted}."))
                })
                .map(|_| message)
        })
    };
    let general_error = move || {
        error.get().and_then(|(parameter, message)| {
            let field = parameter
                .as_deref()
                .and_then(|parameter| parameter.strip_prefix("settings."))
                .and_then(|parameter| parameter.split('.').next());
            field.is_none().then_some(message)
        })
    };
    let label = format!("{} settings", spec.name);
    let spec_for_fields = spec.clone();
    let spec_for_events = spec.clone();
    let current_for_connection = current.clone();
    let current_for_secrets = current.clone();
    view! {
        <form class="stack" on:submit=move |event: web_sys::SubmitEvent| { event.prevent_default(); submit_form(); } novalidate aria-label=label>
            <section class="panel">
                <div class="ph"><b>"Connection"</b><a class="link" href=spec.docs_url.clone() target="_blank" rel="noreferrer">"Setup guide →"</a></div>
                <div class="pb stack">
                    {move || {
                        let _ = revision.get();
                        let spec = spec_for_fields.clone();
                        let values_now = values.get_untracked();
                        spec.fields.iter().filter(|field| field_applies(&spec, field, &values_now)).map(|field| {
                            let field = field.clone();
                            let id = format!("f-{}", field.key);
                            match field.kind.as_str() {
                                "boolean" => {
                                    let key = field.key.clone();
                                    let checked = values.get_untracked().get(&key) == Some(&serde_json::Value::Bool(true));
                                    view! {
                                        {if let Some(hint) = field.hint.clone() {
                                            view! {
                                                <Check
                                                    checked=checked
                                                    label=field.label.clone()
                                                    hint=hint
                                                    on_change=Callback::new(move |value: bool| {
                                                        values.update(|values| { values.insert(key.clone(), serde_json::Value::Bool(value)); });
                                                        revision.update(|value| *value += 1);
                                                    })
                                                />
                                            }.into_any()
                                        } else {
                                            view! {
                                                <Check
                                                    checked=checked
                                                    label=field.label.clone()
                                                    on_change=Callback::new(move |value: bool| {
                                                        values.update(|values| { values.insert(key.clone(), serde_json::Value::Bool(value)); });
                                                        revision.update(|value| *value += 1);
                                                    })
                                                />
                                            }.into_any()
                                        }}
                                    }.into_any()
                                }
                                "select" => {
                                    let key = field.key.clone();
                                    let current_value = values.get_untracked().get(&key).and_then(|value| value.as_str()).map(str::to_string)
                                        .or_else(|| field.options.first().map(|option| option.value.clone())).unwrap_or_default();
                                    let options = field.options.iter().map(|option| view! {
                                        <option value=option.value.clone()>{option.label.clone()}</option>
                                    }).collect_view();
                                    let event_key = key.clone();
                                    view! {
                                        <div class="field">
                                            <label for=id.clone()>{field.label.clone()}</label>
                                            <select id=id class="select" prop:value=current_value on:change=move |event| {
                                                let value = event_target_value(&event);
                                                values.update(|values| { values.insert(event_key.clone(), serde_json::json!(value)); });
                                                revision.update(|value| *value += 1);
                                            }>{options}</select>
                                            {field.hint.clone().map(|hint| view! { <span class="hint">{hint}</span> })}
                                            {error_for_field(&field.key).map(|message| view! { <span class="err" role="alert">{message}</span> })}
                                        </div>
                                    }.into_any()
                                }
                                "tokens" => {
                                    let key = field.key.clone();
                                    let tokens = values.get_untracked().get(&key).cloned().unwrap_or_else(|| serde_json::json!({}));
                                    let steps = partner_events::events("adjust").unwrap_or_default().into_iter().filter(|step| *step != "test").collect::<Vec<_>>();
                                    let inputs = steps.into_iter().map(|step| {
                                        let event_key = key.clone();
                                        let step_value = tokens.get(step).and_then(|value| value.as_str()).unwrap_or_default().to_string();
                                        let input_id = format!("tok-{step}");
                                        view! {
                                            <div class="field">
                                                <label for=input_id.clone()>{partner_events::label(step)}</label>
                                                <input id=input_id class="input mono" prop:value=step_value placeholder="abc123" on:input=move |event| {
                                                    let value = event_target_value(&event);
                                                    values.update(|values| {
                                                        let entry = values.entry(event_key.clone()).or_insert_with(|| serde_json::json!({}));
                                                        if let Some(object) = entry.as_object_mut() {
                                                            object.insert(step.to_string(), serde_json::json!(value));
                                                        }
                                                    });
                                                } />
                                            </div>
                                        }
                                    }).collect_view();
                                    view! {
                                        <fieldset id=id tabindex="-1" class="stack tight" style="border: 0; padding: 0; margin: 0">
                                            <legend class="flabel">{field.label.clone()}</legend>
                                            {field.hint.clone().map(|hint| view! { <span class="section-sub">{hint}</span> })}
                                            <div class="cols">{inputs}</div>
                                            {error_for_field(&field.key).map(|message| view! { <span class="form-err" role="alert">{message}</span> })}
                                        </fieldset>
                                    }.into_any()
                                }
                                "secret" => {
                                    let key = field.key.clone();
                                    let saved = current_for_secrets.as_ref().and_then(|integration| integration.secrets.get(&key)).cloned();
                                    let configured = saved.as_ref().map(|secret| secret.configured).unwrap_or(false);
                                    let secret_value = secrets.get_untracked().get(&key).cloned().unwrap_or_default();
                                    let clear_checked = clear.get_untracked().get(&key).copied().unwrap_or(false);
                                    let hint = if let Some(saved) = saved.filter(|saved| saved.configured) {
                                        format!("Saved: {}. Leave empty to keep it.", saved.hint.clone().unwrap_or_default())
                                    } else {
                                        field.hint.clone().unwrap_or_default()
                                    };
                                    let remove_label = format!("Remove the saved {}", field.label.to_lowercase());
                                    let event_key = key.clone();
                                    let input = if key.ends_with("_json") {
                                        view! {
                                            <textarea id=id.clone() class="input mono" rows="4" prop:value=secret_value placeholder=if configured { "Unchanged".to_string() } else { "{ \"type\": \"service_account\", … }".to_string() } on:input=move |event| {
                                                let value = event_target_value(&event);
                                                secrets.update(|secrets| { secrets.insert(event_key.clone(), value); });
                                            }></textarea>
                                        }.into_any()
                                    } else {
                                        view! {
                                            <input id=id.clone() class="input mono" type="password" autocomplete="off" prop:value=secret_value placeholder=if configured { "Unchanged".to_string() } else { field.placeholder.clone().unwrap_or_default() } on:input=move |event| {
                                                let value = event_target_value(&event);
                                                secrets.update(|secrets| { secrets.insert(event_key.clone(), value); });
                                            } />
                                        }.into_any()
                                    };
                                    let clear_key = key.clone();
                                    view! {
                                        <>
                                            <div class="field">
                                                <label for=id.clone()>{field.label.clone()}</label>
                                                {input}
                                                {(!hint.is_empty()).then(|| view! { <span class="hint">{hint.clone()}</span> })}
                                                {error_for_field(&field.key).map(|message| view! { <span class="err" role="alert">{message}</span> })}
                                            </div>
                                            {(configured && !field.required).then(|| view! {
                                                <Check
                                                    checked=clear_checked
                                                    disabled=!secrets.get_untracked().get(&clear_key).map(|value| value.trim().is_empty()).unwrap_or(true)
                                                    label=remove_label.clone()
                                                    on_change=Callback::new(move |value: bool| {
                                                        clear.update(|clear| { clear.insert(clear_key.clone(), value); });
                                                    })
                                                />
                                            })}
                                        </>
                                    }.into_any()
                                }
                                _ => {
                                    let key = field.key.clone();
                                    let value = string_setting(&values.get_untracked(), &key);
                                    view! {
                                        <div class="field">
                                            <label for=id.clone()>{field.label.clone()}</label>
                                            <input id=id class="input mono" prop:value=value placeholder=field.placeholder.clone().unwrap_or_default() on:input=move |event| {
                                                let value = event_target_value(&event);
                                                values.update(|values| { values.insert(key.clone(), serde_json::json!(value)); });
                                            } />
                                            {field.hint.clone().map(|hint| view! { <span class="hint">{hint}</span> })}
                                            {error_for_field(&field.key).map(|message| view! { <span class="err" role="alert">{message}</span> })}
                                        </div>
                                    }.into_any()
                                }
                            }
                        }).collect_view()
                    }}
                </div>
            </section>
            {(!spec_for_events.connection).then(|| {
                let steps = partner_events::events(&spec_for_events.kind).unwrap_or_default();
                let paywall_steps = steps.iter().copied().filter(|concept| partner_events::is_paywall(concept)).collect::<Vec<_>>();
                let event_steps = steps.iter().copied().filter(|concept| *concept != "test").collect::<Vec<_>>();
                view! {
                    <section class="panel">
                        <div class="ph"><b>"Which events"</b></div>
                        <div class="pb stack">
                            <div class="field">
                                <span class="flabel">"Environment"</span>
                                <Segmented label="Environment".to_string() value=Signal::derive(move || environment.get()) options=vec![("both".to_string(),"Both".to_string()),("production".to_string(),"Production".to_string()),("sandbox".to_string(),"Sandbox".to_string())] on_change=Callback::new(move |value| environment.set(value)) />
                                <span class="hint">"Sandbox events come from TestFlight, Xcode, Google Play license testers and the Test Store."</span>
                            </div>
                            <div class="field">
                                <label for="f-app">"App"</label>
                                <select id="f-app" class="select" prop:value=move || app_id.get() on:change=move |event| app_id.set(event_target_value(&event))>
                                    <option value="">"All apps"</option>
                                    {apps.iter().map(|app| view! { <option value=app.id.clone()>{app.name.clone()}</option> }).collect_view()}
                                </select>
                                <span class="hint">"Send events from every app in the project, or from one app only."</span>
                            </div>
                            {(!paywall_steps.is_empty()).then(|| {
                                let paywall_steps = paywall_steps.clone();
                                let paywall_steps_for_toggle = paywall_steps.clone();
                                let names_for_hint = names;
                                view! {
                                    <fieldset class="stack tight" id="f-paywall" style="border: 0; padding: 0; margin: 0">
                                        <legend class="flabel">"Paywall events"</legend>
                                        <Check
                                            checked=!paywall.get_untracked().is_empty()
                                            label="Send paywall events".to_string()
                                            hint="What customers do on paywalls the SDK shows. They carry the paywall, offering and session, and no revenue. Purchase events keep flowing either way.".to_string()
                                            on_change=Callback::new(move |value: bool| {
                                                if value {
                                                    let chosen = ["paywall_impression", "paywall_close", "paywall_cancel", "paywall_exit_offer", "paywall_component_interacted"]
                                                        .iter().filter(|concept| paywall_steps_for_toggle.contains(concept)).map(|concept| concept.to_string()).collect::<Vec<_>>();
                                                    paywall.set(chosen);
                                                } else {
                                                    paywall.set(Vec::new());
                                                }
                                            })
                                        />
                                        {move || (!paywall.get().is_empty()).then(|| {
                                            let selected = paywall.get();
                                            let names_now = names_for_hint.get();
                                            view! {
                                                <div class="cols">{paywall_steps.iter().map(|concept| {
                                                    let concept = *concept;
                                                    let selected_now = selected.clone();
                                                    let names_now = names_now.clone();
                                                    let sent_as = names_now.get(concept).map(|name| name.trim().to_string()).filter(|name| !name.is_empty()).unwrap_or_else(|| concept.to_string());
                                                    let hint = format!("{} Sent as {}.", paywall_hint(concept), sent_as);
                                                    let change_concept = concept.to_string();
                                                    view! {
                                                        <Check
                                                            checked=selected_now.iter().any(|kind| kind == concept)
                                                            label=partner_events::label(concept).to_string()
                                                            hint=hint
                                                            on_change=Callback::new(move |value: bool| {
                                                                if value {
                                                                    paywall.update(|selected| { if !selected.iter().any(|kind| kind == &change_concept) { selected.push(change_concept.clone()); } });
                                                                } else {
                                                                    paywall.update(|selected| selected.retain(|kind| kind != &change_concept));
                                                                }
                                                            })
                                                        />
                                                    }
                                                }).collect_view()}</div>
                                            }.into_any()
                                        })}
                                    </fieldset>
                                }.into_any()
                            })}
                            {spec_for_events.event_names.then(|| {
                                let names_signal = names;
                                view! {
                                    <Disclosure title="Event names".to_string() sub="Defaults match RevenueCat's, so existing dashboards keep working. Override any of them.".to_string()>
                                        <div class="cols">{event_steps.iter().map(|concept| {
                                            let concept = *concept;
                                            let input_id = format!("name-{concept}");
                                            let value = names_signal.get_untracked().get(concept).cloned().unwrap_or_default();
                                            let change_concept = concept.to_string();
                                            let placeholder = concept.to_string();
                                            view! {
                                                <div class="field">
                                                    <label for=input_id.clone()>{partner_events::label(concept)}</label>
                                                    <input id=input_id class="input mono" prop:value=value placeholder=placeholder on:input=move |event| {
                                                        let value = event_target_value(&event);
                                                        names_signal.update(|names| { names.insert(change_concept.clone(), value); });
                                                    } />
                                                </div>
                                            }
                                        }).collect_view()}</div>
                                    </Disclosure>
                                }.into_any()
                            })}
                        </div>
                    </section>
                }.into_any()
            })}
            {move || general_error().map(|message| view! { <div class="banner err" role="alert">{message}</div> })}
            <div class="hrow">
                <button type="submit" class="btn btn-dark" disabled=move || busy.get()>{move || if busy.get() { "Saving…".to_string() } else if current_for_connection.is_some() { "Save changes".to_string() } else { format!("Connect {}", spec_for_events.name) }}</button>
            </div>
        </form>
    }
}

fn paywall_hint(concept: &str) -> &'static str {
    match concept {
        "paywall_impression" => "A paywall is shown to a customer.",
        "paywall_close" => "The customer closes a paywall.",
        "paywall_cancel" => "The customer dismisses the store's payment sheet.",
        "paywall_exit_offer" => "An exit offer is shown when the customer leaves a paywall.",
        "paywall_component_interacted" => {
            "The customer changes a control: a tab, package, button or sheet."
        }
        "paywall_purchase_initiated" => "The customer taps buy on a paywall (FullRevenue).",
        "paywall_purchase_error" => "A purchase started on a paywall fails (FullRevenue).",
        _ => "",
    }
}

#[component]
fn Deliveries(project_id: String, integration: Integration) -> impl IntoView {
    let status = RwSignal::new("all".to_string());
    let rows = RwSignal::new(Vec::<IntegrationDelivery>::new());
    let next = RwSignal::new(None::<String>);
    let loading = RwSignal::new(true);
    let error = RwSignal::new(None::<String>);
    let reload = RwSignal::new(0_u32);
    let busy = RwSignal::new(None::<String>);
    let open = RwSignal::new(None::<IntegrationDelivery>);
    let integration_id = integration.id.clone();
    let project_for_load = project_id.clone();

    Effect::new(move |_| {
        let _ = reload.get();
        let status_now = status.get();
        let project = project_for_load.clone();
        let id = integration_id.clone();
        loading.set(true);
        spawn_local(async move {
            match integrations_lib::deliveries(&project, &id, &status_now).await {
                Ok(answer) => {
                    error.set(None);
                    rows.set(answer.items);
                    next.set(answer.next_page);
                }
                Err(failure) => error.set(Some(failure.message)),
            }
            loading.set(false);
        });
    });
    let project_for_more = project_id.clone();
    let id_for_more = integration.id.clone();
    let load_more = {
        move || {
            let Some(url) = next.get_untracked() else {
                return;
            };
            let _ = project_for_more;
            let _ = id_for_more;
            loading.set(true);
            spawn_local(async move {
                if let Ok(answer) =
                    api::get::<integrations_lib::IntegrationDeliveryList>(&url).await
                {
                    rows.update(|rows| rows.extend(answer.items));
                    next.set(answer.next_page);
                }
                loading.set(false);
            });
        }
    };
    let project_for_retry = project_id.clone();
    let id_for_retry = integration.id.clone();
    let retry = Callback::new(move |delivery: IntegrationDelivery| {
        let project = project_for_retry.clone();
        let integration_id = id_for_retry.clone();
        busy.set(Some(delivery.id.clone()));
        spawn_local(async move {
            let _ = integrations_lib::retry(&project, &integration_id, &delivery.id).await;
            busy.set(None);
            reload.update(|value| *value += 1);
        });
    });
    let project_for_replay = project_id.clone();
    let id_for_replay = integration.id.clone();
    let replay = Callback::new(move |()| {
        let project = project_for_replay.clone();
        let integration_id = id_for_replay.clone();
        busy.set(Some("replay".to_string()));
        spawn_local(async move {
            let body = serde_json::json!({ "status": "failed_and_skipped" });
            let _ = api::post::<serde_json::Value, _>(
                &format!(
                    "/v2/projects/{project}/integrations/partners/{integration_id}/actions/replay"
                ),
                &body,
            )
            .await;
            busy.set(None);
            reload.update(|value| *value += 1);
        });
    });
    let project_for_drawer = project_id.clone();
    let id_for_drawer = integration.id.clone();
    view! {
        <section class="panel" id="deliveries">
            <div class="ph wrap">
                <b>"Deliveries"</b>
                <span class="hrow">
                    <Segmented label="Delivery status".to_string() value=Signal::derive(move || status.get()) options=vec![("all".to_string(),"All".to_string()),("delivered".to_string(),"Delivered".to_string()),("failed".to_string(),"Failed".to_string()),("skipped".to_string(),"Skipped".to_string()),("pending".to_string(),"Pending".to_string())] on_change=Callback::new(move |value| status.set(value)) />
                    <button type="button" class="btn btn-line" disabled=move || busy.get().as_deref() == Some("replay") on:click=move |_| replay.run(())>{move || if busy.get().as_deref() == Some("replay") { "Replaying…".to_string() } else { "Replay failed".to_string() }}</button>
                    <button type="button" class="ib" aria-label="Refresh deliveries" on:click=move |_| reload.update(|value| *value += 1)><Icon name="refresh" /></button>
                </span>
            </div>
            {move || loading.get().then(|| view! { <div class="pb subtle">"Loading deliveries…"</div> })}
            {move || error.get().map(|message| view! { <div class="pb"><div class="banner err" role="alert">{message}</div></div> })}
            {move || (rows.get().is_empty() && !loading.get() && error.get().is_none()).then(|| {
                let message = if status.get() == "all" {
                    "No deliveries yet. Send a test event, or make a purchase, and it shows up here within seconds.".to_string()
                } else {
                    format!("No {} deliveries.", status.get())
                };
                view! { <div class="pb section-sub">{message}</div> }
            })}
            {move || (!rows.get().is_empty()).then(|| {
                let rows_now = rows.get();
                view! {
                    <div class="tbl">
                        <table>
                            <thead><tr><th>"Event"</th><th>"Sent as"</th><th>"Status"</th><th>"Attempts"</th><th>"Response"</th><th>"Created"</th><th aria-label="Actions"></th></tr></thead>
                            <tbody>{rows_now.into_iter().map(|delivery| {
                                let click = delivery.clone();
                                let key = delivery.clone();
                                let retry_delivery = delivery.clone();
                                let details_delivery = delivery.clone();
                                let status_tone = delivery_tone(&delivery.status);
                                let is_delivered = delivery.status == "delivered";
                                let response = delivery.response_status.map(|status| format!("{status:.0}")).unwrap_or_else(|| if delivery.attempts > 0.0 { "No answer".to_string() } else { "—".to_string() });
                                let ms = delivery.response_ms.map(|ms| format!(" · {ms:.0} ms")).unwrap_or_default();
                                let tone = event_tone(&delivery.event_type);
                                let can_retry = !matches!(delivery.status.as_str(), "delivered" | "pending" | "held");
                                let busy_now = busy.get().as_deref() == Some(delivery.id.as_str());
                                view! {
                                    <tr class="row" tabindex="0" on:click=move |_| open.set(Some(click.clone())) on:keydown=move |event: web_sys::KeyboardEvent| { if event.key() == "Enter" { open.set(Some(key.clone())); } }>
                                        <td><Tag tone=tone>{delivery.event_type.clone()}</Tag><span class="cellsub mono" title=delivery.event_id.clone()>{short_id(&delivery.event_id)}</span></td>
                                        <td class="mono">{delivery.sent_as.clone().unwrap_or_else(|| "—".to_string())}</td>
                                        <td><Tag tone=status_tone>{delivery.status.clone()}</Tag>{delivery.last_error.clone().filter(|_| !is_delivered).map(|error| view! { <span class="cellsub">{error}</span> })}</td>
                                        <td class="num">{delivery.attempts}</td>
                                        <td class="num">{response}<span class="subtle">{ms}</span></td>
                                        <td title=fmt::date_time(delivery.created_at)>{fmt::ago(delivery.created_at, js_sys::Date::now())}</td>
                                        <td class="amt"><span class="hrow" style="justify-content: flex-end; flex-wrap: nowrap" on:click=move |event| event.stop_propagation()>
                                            <button type="button" class="btn btn-ghost" on:click=move |_| open.set(Some(details_delivery.clone()))>"Details"</button>
                                            {can_retry.then(|| view! {
                                                <button type="button" class="btn btn-line" disabled=busy_now on:click=move |_| retry.run(retry_delivery.clone())>{if busy_now { "Retrying…" } else { "Retry" }}</button>
                                            })}
                                        </span></td>
                                    </tr>
                                }
                            }).collect_view()}</tbody>
                        </table>
                    </div>
                }
            })}
            {move || next.get().is_some().then(|| view! {
                <div class="pb"><button type="button" class="btn btn-line" disabled=move || loading.get() on:click=move |_| load_more()>{move || if loading.get() { "Loading…" } else { "Load more" }}</button></div>
            })}
            {move || open.get().map(|delivery| view! {
                <DeliveryDrawer
                    project_id=project_for_drawer.clone()
                    integration_id=id_for_drawer.clone()
                    delivery=delivery
                    on_close=Callback::new(move |_| open.set(None))
                    on_change=Callback::new(move |_| reload.update(|value| *value += 1))
                />
            })}
        </section>
    }
}

#[component]
fn DeliveryDrawer(
    project_id: String,
    integration_id: String,
    delivery: IntegrationDelivery,
    on_close: Callback<()>,
    on_change: Callback<()>,
) -> impl IntoView {
    let detail = RwSignal::new(None::<crate::pages::webhooks_lib::DeliveryDetail>);
    let error = RwSignal::new(None::<String>);
    let loading = RwSignal::new(true);
    let reload = RwSignal::new(0_u32);
    let retrying = RwSignal::new(false);
    let project_for_load = project_id.clone();
    let integration_for_load = integration_id.clone();
    let delivery_id = delivery.id.clone();
    Effect::new(move |_| {
        let _ = reload.get();
        let project = project_for_load.clone();
        let integration = integration_for_load.clone();
        let id = delivery_id.clone();
        spawn_local(async move {
            match integrations_lib::delivery(&project, &integration, &id).await {
                Ok(answer) => {
                    detail.set(Some(answer));
                    error.set(None);
                }
                Err(failure) => error.set(Some(failure.message)),
            }
            loading.set(false);
        });
    });
    let close = on_close;
    let handle =
        window_event_listener(leptos::ev::keydown, move |event: web_sys::KeyboardEvent| {
            if event.key() == "Escape" {
                close.run(());
            }
        });
    on_cleanup(move || handle.remove());
    let scrim = move |event: web_sys::MouseEvent| {
        let same = event
            .target()
            .zip(event.current_target())
            .map(|(target, current)| target == current)
            .unwrap_or(false);
        if same {
            on_close.run(());
        }
    };
    let project_for_retry = project_id.clone();
    let integration_for_retry = integration_id.clone();
    let delivery_for_retry = delivery.id.clone();
    let retry = Callback::new(move |()| {
        if retrying.get_untracked() {
            return;
        }
        retrying.set(true);
        let project = project_for_retry.clone();
        let integration = integration_for_retry.clone();
        let id = delivery_for_retry.clone();
        spawn_local(async move {
            let _ = integrations_lib::retry(&project, &integration, &id).await;
            retrying.set(false);
            reload.update(|value| *value += 1);
            on_change.run(());
        });
    });
    let title = format!(
        "{} · {}",
        delivery.event_type,
        delivery
            .sent_as
            .clone()
            .unwrap_or_else(|| short_id(&delivery.event_id))
    );
    view! {
        <div class="drawer-scrim" on:mousedown=scrim>
            <aside class="drawer" role="dialog" aria-modal="true" aria-label="Delivery details">
                <div class="drawer-h">
                    <div style="min-width: 0">
                        <span class="label">"Delivery details"</span>
                        <h2>{title}</h2>
                    </div>
                    <button type="button" class="ib" aria-label="Close delivery details" on:click=move |_| on_close.run(())><Icon name="close" /></button>
                </div>
                <div class="drawer-b">
                    {move || detail.get().map(|detail| {
                        let status = detail.status.clone();
                        let tone = delivery_tone(&status);
                        let show_error = status != "delivered";
                        let attempts = detail.attempts;
                        let created = detail.created_at;
                        let last_error = detail.last_error.clone();
                        let attempts_log = detail.attempt_log.clone();
                        let kept = detail.attempt_log_kept_days;
                        let curl = detail.curl.clone();
                        view! {
                            <>
                                <div class="hrow" style="flex-wrap: wrap; gap: 8px">
                                    <Tag tone=tone>{status.clone()}</Tag>
                                    <span class="subtle">{format!("{attempts} attempt{} · created {}", if attempts == 1 { "" } else { "s" }, fmt::date_time(created))}</span>
                                </div>
                                {last_error.filter(|_| show_error).map(|error| view! { <div class="banner err" role="status">{error}</div> })}
                                {curl.map(|curl| view! { <CodeBlock label="Request (cURL)".to_string() code=curl /> })}
                                <section class="drawer-s" aria-label="Attempts">
                                    <h3>"Attempts"</h3>
                                    {if attempts_log.is_empty() {
                                        view! { <p class="subtle" style="margin: 0">{"Not sent yet, or details are kept for "}{kept}{" days."}</p> }.into_any()
                                    } else {
                                        let count = attempts_log.len();
                                        view! {
                                            <ol class="drawer-attempts">{attempts_log.iter().rev().enumerate().map(|(index, attempt)| {
                                                let number = count - index;
                                                let ok = attempt.response_status.map(|status| (200.0..300.0).contains(&status)).unwrap_or(false);
                                                let label = attempt.response_status.map(|status| format!("HTTP {status:.0}")).unwrap_or_else(|| "No answer".to_string());
                                                let tone = if ok { "up" } else { "down" };
                                                view! {
                                                    <li>
                                                        <div class="hrow" style="flex-wrap: wrap; gap: 8px">
                                                            <b>{format!("Attempt {number}")}</b>
                                                            <Tag tone=tone>{label}</Tag>
                                                            {attempt.response_ms.map(|ms| view! { <span class="subtle mono">{format!("{ms:.0} ms")}</span> })}
                                                            <span class="subtle" title=fmt::date_time(attempt.attempted_at)>{fmt::date_time(attempt.attempted_at)}</span>
                                                        </div>
                                                        {attempt.error.clone().map(|error| view! { <p class="drawer-err">{error}</p> })}
                                                        <CodeBlock label="Response body (first 4 KB)".to_string() code=attempt.response_body.clone().map(|body| crate::pages::webhooks_lib::pretty(&body)).unwrap_or_else(|| "(empty)".to_string()) />
                                                    </li>
                                                }
                                            }).collect_view()}</ol>
                                        }.into_any()
                                    }}
                                </section>
                            </>
                        }.into_any()
                    })}
                    {move || (detail.get().is_none() && error.get().is_some()).then(|| view! {
                        <div class="banner err" role="alert">{error.get().unwrap_or_default()}</div>
                    })}
                    {move || loading.get().then(|| view! { <p class="subtle">"Loading the delivery…"</p> })}
                </div>
                <div class="drawer-f">
                    {move || detail.get().filter(|detail| detail.status != "delivered" && detail.status != "held" && !(detail.status == "pending" && detail.next_attempt_at.map(|at| at <= js_sys::Date::now()).unwrap_or(false))).map(|_| view! {
                        <button type="button" class="btn btn-dark" disabled=move || retrying.get() on:click=move |_| retry.run(())><Icon name="refresh" />{move || if retrying.get() { "Retrying…" } else { "Retry now" }}</button>
                    })}
                    <button type="button" class="btn btn-line" on:click=move |_| on_close.run(())>"Done"</button>
                </div>
            </aside>
        </div>
    }
}

#[component]
fn TestDialog(
    project_id: String,
    integration: Integration,
    name: String,
    on_close: Callback<()>,
    on_sent: Callback<()>,
) -> impl IntoView {
    let user = RwSignal::new(String::new());
    let sending = RwSignal::new(false);
    let send = {
        let project = project_id;
        let id = integration.id.clone();
        move || {
            if sending.get_untracked() {
                return;
            }
            sending.set(true);
            let project = project.clone();
            let id = id.clone();
            let user = user.get_untracked();
            spawn_local(async move {
                let body = if user.trim().is_empty() {
                    serde_json::json!({})
                } else {
                    serde_json::json!({ "app_user_id": user.trim() })
                };
                let _ = api::post::<serde_json::Value, _>(
                    &format!("/v2/projects/{project}/integrations/partners/{id}/test"),
                    &body,
                )
                .await;
                sending.set(false);
                on_sent.run(());
            });
        }
    };
    let send = std::rc::Rc::new(send);
    let send_button = send.clone();
    let close = on_close;
    let footer = view! {
        <button type="button" class="btn btn-line" on:click=move |_| close.run(())>"Cancel"</button>
        <button type="button" class="btn btn-dark" disabled=move || sending.get() on:click=move |_| send_button()>{move || if sending.get() { "Sending…".to_string() } else { "Send test event".to_string() }}</button>
    }
    .into_any();
    view! {
        <Dialog title="Send a test event".to_string() footer=footer on_close=on_close>
            <p class="section-sub">"FullRevenue sends a TEST event to "{name}" now. Attribution partners need the customer's device ids, so enter an app user ID whose attributes include them."</p>
            <div class="field">
                <label for="test-user">"App user ID (optional)"</label>
                <input id="test-user" class="input mono" prop:value=move || user.get() on:input=move |event| user.set(event_target_value(&event)) placeholder="$RCAnonymousID:… or your user id" />
            </div>
        </Dialog>
    }
}
