//! Webhook integrations, ported from `apps/dashboard/src/pages/setup/Webhooks.tsx` and
//! `components/DeliveryDrawer.tsx`: the list (`/integrations/webhooks`), one webhook with its
//! delivery log (`/integrations/webhooks/{id}`), the delivery drawer with the request, headers,
//! body, cURL, attempts and response, and Retry / Send test event / Pause / Delete.

use leptos::prelude::*;
use leptos_router::hooks::{use_navigate, use_params_map};
use leptos_router::NavigateOptions;
use wasm_bindgen_futures::spawn_local;

use crate::api;
use crate::components::icons::Icon;
use crate::components::ui::{Menu, MenuItem, Tag};
use crate::fmt;
use crate::pages::catalog::Page;
use crate::pages::settings_ui::{ConfirmDialog, Switch};
use crate::pages::shell::Shell;
use crate::pages::webhooks_lib::{
    self, Delivery, DeliveryDetail, DeliveryRequest, FailingWebhook, Webhook,
};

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

fn env_label(environment: Option<&str>) -> &'static str {
    match environment {
        Some("production") => "Production",
        Some("sandbox") => "Sandbox",
        _ => "Production and sandbox",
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

fn ago_text(created: f64) -> String {
    let now = js_sys::Date::now();
    fmt::ago(created, now)
}

#[component]
fn StatusLine(tone: &'static str, text: String) -> impl IntoView {
    let class = format!("status s-{tone}");
    view! {
        <p class=class role="status">
            <i class=format!("dot {tone}")></i>
            <span>{text}</span>
        </p>
    }
}

#[component]
fn DeliveryStatus(status: String, last_error: Option<String>) -> impl IntoView {
    if status == "held" {
        return view! {
            <>
                <Tag tone="gold">"Held"</Tag>
                <span class="cellsub">"Sent when Pro starts"</span>
            </>
        }
        .into_any();
    }
    let tone = delivery_tone(&status);
    let error = last_error.filter(|_| status != "delivered");
    view! {
        <>
            <Tag tone=tone>{status}</Tag>
            {error.map(|error| view! { <span class="cellsub">{error}</span> })}
        </>
    }
    .into_any()
}

#[component]
fn CodeBlock(label: String, code: String) -> impl IntoView {
    let copied = RwSignal::new(false);
    let value = code.clone();
    let copy = move |_| {
        let value = value.clone();
        if let Some(window) = web_sys::window() {
            let promise = window.navigator().clipboard().write_text(&value);
            spawn_local(async move {
                if wasm_bindgen_futures::JsFuture::from(promise).await.is_ok() {
                    copied.set(true);
                }
            });
        }
    };
    let aria = format!("Copy {label} code");
    view! {
        <div class="codeblock">
            <div class="codeblock-h">
                <span>{label.clone()}</span>
                <button type="button" class="ib" aria-label=aria.clone() title=aria on:click=copy>
                    {move || if copied.get() {
                        view! { <Icon name="check" /> }.into_any()
                    } else {
                        view! { <Icon name="copy" /> }.into_any()
                    }}
                </button>
            </div>
            <pre><code>{code}</code></pre>
        </div>
    }
}

fn key_value(rows: Vec<(&'static str, AnyView)>) -> AnyView {
    let cells = rows
        .into_iter()
        .flat_map(|(label, value)| {
            [
                view! { <div>{label}</div> }.into_any(),
                view! { <div>{value}</div> }.into_any(),
            ]
        })
        .collect_view();
    view! { <div class="kv">{cells}</div> }.into_any()
}

#[component]
pub fn WebhooksPage() -> impl IntoView {
    let params = use_params_map();
    view! {
        {move || {
            let project = params.read().get("id").unwrap_or_default();
            view! { <WebhooksRoute project_id=project /> }
        }}
    }
}

#[component]
fn WebhooksRoute(project_id: String) -> impl IntoView {
    let hooks = RwSignal::new(None::<Vec<Webhook>>);
    let error = RwSignal::new(None::<String>);
    let apps = RwSignal::new(Vec::<webhooks_lib::AppLite>::new());
    let failing = RwSignal::new(Vec::<FailingWebhook>::new());
    let navigate = use_navigate();

    let project_for_hooks = project_id.clone();
    Effect::new(move |_| {
        let path = project_for_hooks.clone();
        spawn_local(async move {
            match webhooks_lib::webhooks(&path).await {
                Ok(items) => hooks.set(Some(items)),
                Err(failure) => error.set(Some(failure.message)),
            }
        });
    });
    let project_for_apps = project_id.clone();
    Effect::new(move |_| {
        let path = project_for_apps.clone();
        spawn_local(async move {
            if let Ok(items) = webhooks_lib::apps(&path).await {
                apps.set(items);
            }
        });
    });
    let project_for_health = project_id.clone();
    Effect::new(move |_| {
        let path = project_for_health.clone();
        spawn_local(async move {
            if let Ok(answer) = webhooks_lib::setup_health(&path).await {
                failing.set(answer.webhooks.failing);
            }
        });
    });

    let project_for_shell = project_id.clone();
    let project_for_crumbs = project_id.clone();
    let project_for_add = project_id.clone();
    let project_for_empty = project_id.clone();
    let project_for_rows = project_id.clone();
    let crumbs = view! {
        <>
            <a href=format!("/projects/{project_for_crumbs}/integrations")>"Integrations"</a>
            <span>"/"</span>
            <b>"Webhooks"</b>
        </>
    }
    .into_any();

    view! {
        <Shell title="Webhooks" project_id=project_for_shell crumbs=crumbs>
            <div class="page">
                <div class="head">
                    <div>
                        <h1>"Webhooks"</h1>
                        <p>"Your server gets a signed POST for every purchase event. Only HTTP 200 counts as delivered; anything else retries after 5, 10, 20, 40 and 80 minutes."</p>
                    </div>
                    {move || (hooks.get().map(|rows| !rows.is_empty()).unwrap_or(false)).then(|| view! {
                        <div class="actions">
                            <a class="btn btn-dark" href=format!("/projects/{project_for_add}/integrations/webhooks/new")><Icon name="plus" />"Add webhook"</a>
                        </div>
                    })}
                </div>
                {move || error.get().map(|message| view! {
                    <div class="banner err" role="alert">"The webhooks could not be loaded: "{message}</div>
                })}
                {move || (error.get().is_none() && hooks.get().is_none()).then(|| view! {
                    <div class="panel pb subtle">"Loading webhooks…"</div>
                })}
                {move || hooks.get().filter(|rows| rows.is_empty()).map(|_| view! {
                    <div class="empty">
                        <h3>"No webhooks yet"</h3>
                        <p>"Add your server's URL to receive purchases, renewals, cancellations and refunds as they happen. The payload matches RevenueCat's, so existing handlers keep working."</p>
                        <a class="btn btn-dark" href=format!("/projects/{project_for_empty}/integrations/webhooks/new")><Icon name="plus" />"Add webhook"</a>
                    </div>
                })}
                {move || hooks.get().filter(|rows| !rows.is_empty()).map(|rows| {
                    let navigate = navigate.clone();
                    let project = project_for_rows.clone();
                    let failing_now = failing.get();
                    let app_names = apps.get();
                    let body = rows.into_iter().map(|hook| {
                        let navigate = navigate.clone();
                        let project = project.clone();
                        let go = {
                            let navigate = navigate.clone();
                            let project = project.clone();
                            let id = hook.id.clone();
                            move || navigate(&format!("/projects/{project}/integrations/webhooks/{id}"), NavigateOptions::default())
                        };
                        let go_click = go.clone();
                        let go_key = go.clone();
                        let failing = failing_now.iter().find(|failure| failure.id == hook.id);
                        let status = if !hook.enabled {
                            view! { <StatusLine tone="idle" text="Paused".to_string() /> }.into_any()
                        } else if let Some(failure) = failing {
                            let text = failure.last_status.map(|status| format!("Failing (HTTP {status:.0})")).unwrap_or_else(|| "Failing".to_string());
                            view! { <StatusLine tone="bad" text=text /> }.into_any()
                        } else {
                            view! { <StatusLine tone="ok" text="Healthy".to_string() /> }.into_any()
                        };
                        let app = hook.app_id.as_ref().and_then(|id| app_names.iter().find(|app| &app.id == id).map(|app| app.name.clone())).or(hook.app_id.clone()).unwrap_or_else(|| "All apps".to_string());
                        let environment = hook.environment.clone().unwrap_or_else(|| "Both".to_string());
                        let tone = if hook.environment.as_deref() == Some("sandbox") { "info" } else { "muted" };
                        let events = if hook.event_types.is_empty() { "All events".to_string() } else { format!("{} selected", hook.event_types.len()) };
                        let _ = &project;
                        view! {
                            <tr class="row" tabindex="0" on:click=move |_| go_click() on:keydown=move |event: web_sys::KeyboardEvent| { if event.key() == "Enter" { go_key(); } }>
                                <td><b>{hook.name.clone()}</b></td>
                                <td class="url" title=hook.url.clone()>{hook.url.clone()}</td>
                                <td><Tag tone=tone>{environment}</Tag></td>
                                <td>{app}</td>
                                <td>{events}</td>
                                <td>{status}</td>
                            </tr>
                        }
                    }).collect_view();
                    view! {
                        <div class="panel tbl">
                            <table>
                                <thead><tr><th>"Name"</th><th>"URL"</th><th>"Environment"</th><th>"Apps"</th><th>"Events"</th><th>"Status"</th></tr></thead>
                                <tbody>{body}</tbody>
                            </table>
                        </div>
                    }
                })}
            </div>
        </Shell>
    }
}

#[component]
pub fn WebhookDetailPage() -> impl IntoView {
    let params = use_params_map();
    view! {
        {move || {
            let read = params.read();
            let project = read.get("id").unwrap_or_default();
            let webhook = read.get("webhook_id").unwrap_or_default();
            drop(read);
            view! { <WebhookDetailRoute project_id=project webhook_id=webhook /> }
        }}
    }
}

#[component]
fn WebhookDetailRoute(project_id: String, webhook_id: String) -> impl IntoView {
    let hook = RwSignal::new(None::<Webhook>);
    let hook_error = RwSignal::new(None::<String>);
    let apps = RwSignal::new(Vec::<webhooks_lib::AppLite>::new());
    let status = RwSignal::new("all".to_string());
    let rows = RwSignal::new(Vec::<Delivery>::new());
    let next = RwSignal::new(None::<String>);
    let deliveries_loading = RwSignal::new(true);
    let deliveries_error = RwSignal::new(None::<String>);
    let reload = RwSignal::new(0_u32);
    let open_delivery = RwSignal::new(None::<Delivery>);
    let deleting = RwSignal::new(false);
    let sending = RwSignal::new(false);
    let retrying = RwSignal::new(None::<String>);
    let navigate = use_navigate();

    let project_for_hook = project_id.clone();
    let webhook_for_hook = webhook_id.clone();
    Effect::new(move |_| {
        let path = project_for_hook.clone();
        let id = webhook_for_hook.clone();
        spawn_local(async move {
            match webhooks_lib::webhook(&path, &id).await {
                Ok(answer) => hook.set(Some(answer)),
                Err(failure) => hook_error.set(Some(failure.message)),
            }
        });
    });
    let project_for_apps = project_id.clone();
    Effect::new(move |_| {
        let path = project_for_apps.clone();
        spawn_local(async move {
            if let Ok(items) = webhooks_lib::apps(&path).await {
                apps.set(items);
            }
        });
    });

    let project_for_deliveries = project_id.clone();
    let webhook_for_deliveries = webhook_id.clone();
    Effect::new(move |_| {
        let _ = reload.get();
        let filter = status.get();
        if hook.get().is_none() {
            return;
        }
        deliveries_loading.set(true);
        deliveries_error.set(None);
        next.set(None);
        let path = project_for_deliveries.clone();
        let id = webhook_for_deliveries.clone();
        spawn_local(async move {
            match webhooks_lib::deliveries(&path, &id, &filter, None).await {
                Ok(page) => {
                    rows.set(page.items);
                    next.set(page.next_page);
                }
                Err(failure) => deliveries_error.set(Some(failure.message)),
            }
            deliveries_loading.set(false);
        });
    });

    let refresh = Callback::new(move |()| reload.update(|value| *value += 1));
    let load_more = {
        let rows_now = rows;
        Callback::new(move |()| {
            let Some(url) = next.get_untracked() else {
                return;
            };
            let rows_now = rows_now;
            let next_signal = next;
            let error = deliveries_error;
            deliveries_loading.set(true);
            spawn_local(async move {
                match api::get::<Page<Delivery>>(&url).await {
                    Ok(page) => {
                        rows_now.update(|rows| rows.extend(page.items));
                        next_signal.set(page.next_page);
                    }
                    Err(failure) => error.set(Some(failure.message)),
                }
                deliveries_loading.set(false);
            });
        })
    };

    let project_for_send = project_id.clone();
    let webhook_for_send = webhook_id.clone();
    let send_test = Callback::new(move |()| {
        if sending.get_untracked() {
            return;
        }
        sending.set(true);
        let path = project_for_send.clone();
        let id = webhook_for_send.clone();
        spawn_local(async move {
            let _ = webhooks_lib::send_test(&path, &id).await;
            sending.set(false);
            reload.update(|value| *value += 1);
        });
    });

    let project_for_toggle = project_id.clone();
    let webhook_for_toggle = webhook_id.clone();
    let toggle = Callback::new(move |enabled: bool| {
        let path = project_for_toggle.clone();
        let id = webhook_for_toggle.clone();
        spawn_local(async move {
            if webhooks_lib::set_enabled(&path, &id, enabled).await.is_ok() {
                hook.update(|hook| {
                    if let Some(hook) = hook {
                        hook.enabled = enabled;
                    }
                });
            }
        });
    });

    let project_for_retry = project_id.clone();
    let webhook_for_retry = webhook_id.clone();
    let retry = Callback::new(move |delivery: Delivery| {
        if retrying.get_untracked().is_some() {
            return;
        }
        retrying.set(Some(delivery.id.clone()));
        let path = project_for_retry.clone();
        let id = webhook_for_retry.clone();
        let delivery_id = delivery.id.clone();
        spawn_local(async move {
            let _ = webhooks_lib::retry_delivery(&path, &id, &delivery_id).await;
            retrying.set(None);
            reload.update(|value| *value += 1);
        });
    });

    let project_for_delete = project_id.clone();
    let webhook_for_delete = webhook_id.clone();
    let navigate_for_delete = navigate.clone();
    let delete = Callback::new(move |()| {
        let path = project_for_delete.clone();
        let id = webhook_for_delete.clone();
        let navigate = navigate_for_delete.clone();
        spawn_local(async move {
            if webhooks_lib::delete_webhook(&path, &id).await.is_ok() {
                navigate(
                    &format!("/projects/{path}/integrations/webhooks"),
                    NavigateOptions::default(),
                );
            }
        });
        deleting.set(false);
    });

    let project_for_shell = project_id.clone();
    let project_for_crumbs = project_id.clone();
    let project_for_webhook_link = project_id.clone();
    let project_for_drawer = project_id.clone();
    let webhook_for_drawer = webhook_id.clone();
    let navigate_for_back = navigate.clone();
    let crumbs_name = move || {
        hook.get()
            .map(|hook| hook.name)
            .unwrap_or_else(|| "Webhook".to_string())
    };
    let crumbs = view! {
        <>
            <a href=format!("/projects/{project_for_crumbs}/integrations")>"Integrations"</a>
            <span>"/"</span>
            <a href=format!("/projects/{project_for_webhook_link}/integrations/webhooks")>"Webhooks"</a>
            <span>"/"</span>
            <b>{crumbs_name}</b>
        </>
    }
    .into_any();

    view! {
        <Shell title="Webhook" project_id=project_for_shell.clone() crumbs=crumbs>
            <div class="page">
                {move || match (hook_error.get(), hook.get()) {
                    (Some(_), _) => view! {
                        <div class="empty">
                            <h3>"This webhook does not exist"</h3>
                            <p>"It may have been deleted."</p>
                            <button type="button" class="btn btn-line" on:click={
                                let navigate = navigate_for_back.clone();
                                let project = project_for_shell.clone();
                                move |_| navigate(&format!("/projects/{project}/integrations/webhooks"), NavigateOptions::default())
                            }>"Back to webhooks"</button>
                        </div>
                    }.into_any(),
                    (None, None) => view! { <div class="panel pb subtle">"Loading…"</div> }.into_any(),
                    (None, Some(w)) => {
                        let app_names = apps.get();
                        let app = w.app_id.as_ref().and_then(|id| app_names.iter().find(|app| &app.id == id).map(|app| app.name.clone())).or(w.app_id.clone()).unwrap_or_else(|| "All apps".to_string());
                        let events = if w.event_types.is_empty() {
                            view! { "All events" }.into_any()
                        } else {
                            let tags = w.event_types.iter().map(|event| {
                                let label = event.to_uppercase();
                                view! { <Tag tone=event_tone(&label)>{label}</Tag> }
                            }).collect_view();
                            view! { <span class="hrow">{tags}</span> }.into_any()
                        };
                        let enabled = w.enabled;
                        let send = send_test;
                        let toggle = toggle;
                        let delete = delete;
                        let deleting_signal = deleting;
                        let rows_now = rows.get();
                        let next_now = next.get();
                        let loading = deliveries_loading.get();
                        let error = deliveries_error.get();
                        let status_now = status.get();
                        let project = project_id.clone();
                        let webhook = webhook_id.clone();
                        let w_id = w.id.clone();
                        let w_name = w.name.clone();
                        let w_url = w.url.clone();
                        let w_environment = w.environment.clone();
                        let w_created = w.created_at;
                        let w_events_len = w.event_types.len();
                        let _ = w_events_len;
                        let can_pause = enabled;
                        view! {
                            <>
                                <div class="head">
                                    <div>
                                        <h1>{w.name.clone()}</h1>
                                        <p><span class="mono">{w.url.clone()}</span></p>
                                    </div>
                                    <div class="actions">
                                        <button type="button" class="btn btn-dark" disabled=move || sending.get() || !can_pause
                                            title=if can_pause { String::new() } else { "Turn deliveries on to send a test event".to_string() }
                                            on:click=move |_| send.run(())>
                                            <Icon name="send" />
                                            {move || if sending.get() { "Sending…" } else { "Send test event" }}
                                        </button>
                                        <a class="btn btn-line" href=format!("/projects/{project}/integrations/webhooks/{webhook}/edit")><Icon name="edit" />"Edit"</a>
                                        <Menu label="More actions".to_string() items=vec![
                                            MenuItem { danger: true, ..MenuItem::action("Delete webhook", "trash", Callback::new(move |_| deleting_signal.set(true))) },
                                        ] />
                                    </div>
                                </div>
                                {(!enabled).then(|| view! {
                                    <div class="banner" role="status">"Deliveries are paused. New events are not sent to this URL; queued retries wait until you turn deliveries back on."</div>
                                })}
                                {key_value(vec![
                                    ("Deliveries", view! {
                                        <span class="hrow">
                                            <Switch checked=Signal::derive(move || enabled) label=if enabled { "On".to_string() } else { "Paused".to_string() } on_click=toggle />
                                        </span>
                                    }.into_any()),
                                    ("Environment", view! { {env_label(w_environment.as_deref())} }.into_any()),
                                    ("Apps", view! { {app.clone()} }.into_any()),
                                    ("Events", events),
                                    ("Signature", view! {
                                        <>"Each request is signed with "<span class="mono">"X-RevenueCat-Webhook-Signature"</span>" using the secret shown when the webhook was created."</>
                                    }.into_any()),
                                    ("Created", view! { {fmt::date_time(w_created)} }.into_any()),
                                    ("Webhook ID", view! { <span class="mono">{w_id.clone()}</span> }.into_any()),
                                ])}
                                <section class="panel">
                                    <div class="ph wrap">
                                        <b>"Deliveries"</b>
                                        <span class="hrow">
                                            <div class="seg" role="group" aria-label="Delivery status">
                                                {[("all", "All"), ("pending", "Pending"), ("delivered", "Delivered"), ("failed", "Failed")].into_iter().map(|(value, label)| view! {
                                                    <button type="button" aria-pressed=move || (status.get() == value).to_string() on:click=move |_| status.set(value.to_string())>{label}</button>
                                                }).collect_view()}
                                            </div>
                                            <button type="button" class="ib" aria-label="Refresh deliveries" on:click=move |_| refresh.run(())><Icon name="refresh" /></button>
                                        </span>
                                    </div>
                                    {error.clone().map(|message| view! {
                                        <div class="pb"><div class="banner err" role="alert">{message}</div></div>
                                    })}
                                    {loading.then(|| view! { <div class="pb subtle">"Loading deliveries…"</div> })}
                                    {(!loading && rows_now.is_empty() && error.is_none()).then(|| view! {
                                        <div class="pb section-sub">
                                            {if status_now == "all" {
                                                "No deliveries yet. Click Send test event, or make a purchase, and it shows up here within seconds.".to_string()
                                            } else {
                                                format!("No {status_now} deliveries.")
                                            }}
                                        </div>
                                    })}
                                    {(!rows_now.is_empty()).then(|| {
                                        let table_rows = rows_now.into_iter().map(|delivery| {
                                            let delivery_for_click = delivery.clone();
                                            let delivery_for_key = delivery.clone();
                                            let delivery_for_details = delivery.clone();
                                            let delivery_for_retry = delivery.clone();
                                            let retry_id = delivery.id.clone();
                                            let status = delivery.status.clone();
                                            let event_id = delivery.event_id.clone();
                                            let event_type = delivery.event_type.clone();
                                            let attempts = delivery.attempts;
                                            let response_status = delivery.response_status;
                                            let response_ms = delivery.response_ms;
                                            let next_attempt = delivery.next_attempt_at;
                                            let created = delivery.created_at;
                                            let last_error = delivery.last_error.clone();
                                            let response = if let Some(status) = response_status {
                                                view! { {format!("{status:.0}")} }.into_any()
                                            } else if attempts > 0 {
                                                view! { "No answer" }.into_any()
                                            } else {
                                                view! { "—" }.into_any()
                                            };
                                            let retry_visible = status != "delivered" && status != "held";
                                            let retry_current = Memo::new(move |_| retrying.get().as_deref() == Some(retry_id.as_str()));
                                            view! {
                                                <tr class="row" tabindex="0" on:click=move |_| open_delivery.set(Some(delivery_for_click.clone())) on:keydown=move |event: web_sys::KeyboardEvent| { if event.key() == "Enter" { open_delivery.set(Some(delivery_for_key.clone())); } }>
                                                    <td>
                                                        <Tag tone=event_tone(&event_type)>{event_type.clone()}</Tag>
                                                        <span class="cellsub mono" title=event_id.clone()>{short_id(&event_id)}</span>
                                                    </td>
                                                    <td><DeliveryStatus status=status.clone() last_error=last_error.clone() /></td>
                                                    <td class="num">{attempts}</td>
                                                    <td class="num">
                                                        {response}
                                                        {response_ms.map(|ms| view! { <span class="subtle">" · "{format!("{ms:.0}")}" ms"</span> })}
                                                    </td>
                                                    <td>{match (next_attempt, status.as_str()) {
                                                        (Some(at), "pending") if at <= js_sys::Date::now() => "Now".to_string(),
                                                        (Some(at), "pending") => fmt::date_time(at),
                                                        _ => "—".to_string(),
                                                    }}</td>
                                                    <td title=fmt::date_time(created)>{ago_text(created)}</td>
                                                    <td class="amt">
                                                        <span class="hrow" style="justify-content: flex-end; flex-wrap: nowrap;" on:click=move |event| event.stop_propagation()>
                                                            <button type="button" class="btn btn-ghost" on:click=move |_| open_delivery.set(Some(delivery_for_details.clone()))>"Details"</button>
                                                            {retry_visible.then(|| view! {
                                                                <button type="button" class="btn btn-line" disabled=move || retry_current.get() on:click=move |_| retry.run(delivery_for_retry.clone())>
                                                                    {move || if retry_current.get() { "Retrying…" } else { "Retry" }}
                                                                </button>
                                                            })}
                                                        </span>
                                                    </td>
                                                </tr>
                                            }
                                        }).collect_view();
                                        view! {
                                            <div class="tbl">
                                                <table>
                                                    <thead><tr><th>"Event"</th><th>"Status"</th><th>"Attempts"</th><th>"Response"</th><th>"Next attempt"</th><th>"Created"</th><th aria-label="Actions" /></tr></thead>
                                                    <tbody>{table_rows}</tbody>
                                                </table>
                                            </div>
                                        }
                                    })}
                                    {(!loading && next_now.is_some()).then(|| view! {
                                        <div class="pb">
                                            <button type="button" class="btn btn-line" disabled=move || deliveries_loading.get() on:click=move |_| load_more.run(())>
                                                {move || if deliveries_loading.get() { "Loading…" } else { "Load more" }}
                                            </button>
                                        </div>
                                    })}
                                </section>
                                {deleting.get().then(|| view! {
                                    <ConfirmDialog
                                        title=format!("Delete {w_name}?")
                                        confirm_label="Delete webhook".to_string()
                                        danger=true
                                        on_confirm=delete
                                        on_close=Callback::new(move |_| deleting.set(false))
                                    >
                                        {format!("FullRevenue stops sending events to {} right away, and pending retries are dropped. This cannot be undone.", w_url)}
                                    </ConfirmDialog>
                                })}
                            </>
                        }.into_any()
                    }
                }}
            </div>
            {move || open_delivery.get().map(|delivery| view! {
                <DeliveryDrawer
                    project_id=project_for_drawer.clone()
                    webhook_id=webhook_for_drawer.clone()
                    delivery=delivery
                    on_close=Callback::new(move |_| open_delivery.set(None))
                    on_change=Callback::new(move |_| reload.update(|value| *value += 1))
                />
            })}
        </Shell>
    }
}

#[component]
fn DeliveryDrawer(
    project_id: String,
    webhook_id: String,
    delivery: Delivery,
    on_close: Callback<()>,
    on_change: Callback<()>,
) -> impl IntoView {
    let detail = RwSignal::new(None::<DeliveryDetail>);
    let error = RwSignal::new(None::<String>);
    let forbidden = RwSignal::new(false);
    let loading = RwSignal::new(true);
    let reload = RwSignal::new(0_u32);
    let retrying = RwSignal::new(false);
    let project_for_load = project_id.clone();
    let webhook_for_load = webhook_id.clone();
    let delivery_id = delivery.id.clone();
    Effect::new(move |_| {
        let _ = reload.get();
        let path = project_for_load.clone();
        let webhook = webhook_for_load.clone();
        let id = delivery_id.clone();
        spawn_local(async move {
            match webhooks_lib::delivery(&path, &webhook, &id).await {
                Ok(answer) => {
                    detail.set(Some(answer));
                    error.set(None);
                    forbidden.set(false);
                }
                Err(failure) => {
                    forbidden.set(failure.status == 403);
                    error.set(Some(failure.message));
                }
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
    let webhook_for_retry = webhook_id.clone();
    let delivery_for_retry = delivery.id.clone();
    let retry = Callback::new(move |()| {
        if retrying.get_untracked() {
            return;
        }
        retrying.set(true);
        let path = project_for_retry.clone();
        let webhook = webhook_for_retry.clone();
        let id = delivery_for_retry.clone();
        spawn_local(async move {
            let _ = webhooks_lib::retry_delivery(&path, &webhook, &id).await;
            retrying.set(false);
            reload.update(|value| *value += 1);
            on_change.run(());
        });
    });
    let title = format!("{} · {}", delivery.event_type, short_id(&delivery.event_id));
    view! {
        <div class="drawer-scrim" on:mousedown=scrim>
            <aside class="drawer" role="dialog" aria-modal="true" aria-label="Delivery details">
                <div class="drawer-h">
                    <div style="min-width: 0;">
                        <span class="label">"Delivery details"</span>
                        <h2>{title}</h2>
                    </div>
                    <button type="button" class="ib" aria-label="Close delivery details" on:click=move |_| on_close.run(())><Icon name="close" /></button>
                </div>
                <div class="drawer-b">
                    {move || detail.get().map(|detail| {
                        let status = detail.status.clone();
                        let attempts = detail.attempts;
                        let created = detail.created_at;
                        let next_attempt = detail.next_attempt_at;
                        let last_error = detail.last_error.clone();
                        let request = detail.request.clone();
                        let status_tone = delivery_tone(&status);
                        let status_label = status.clone();
                        let attempts_log = detail.attempt_log.clone();
                        let attempts_kept = detail.attempt_log_kept_days;
                        let request_body = detail.request_body.clone();
                        view! {
                            <>
                                <div class="hrow" style="flex-wrap: wrap; gap: 8px;">
                                    {if status == "held" {
                                        view! { <Tag tone="gold">"Held"</Tag><span class="subtle">"Sent when Pro starts"</span> }.into_any()
                                    } else {
                                        view! { <Tag tone=status_tone>{status_label}</Tag> }.into_any()
                                    }}
                                    <span class="subtle">{format!("{attempts} attempt{} · created {}", if attempts == 1 { "" } else { "s" }, fmt::date_time(created))}</span>
                                    {match (next_attempt, status.as_str()) {
                                        (Some(at), "pending") if at <= js_sys::Date::now() => view! { <span class="subtle">"· next attempt now"</span> }.into_any(),
                                        (Some(at), "pending") => view! { <span class="subtle">"· next attempt "{fmt::date_time(at)}</span> }.into_any(),
                                        _ => ().into_any(),
                                    }}
                                </div>
                                {if status == "held" {
                                    view! { <div class="banner warn" role="status">"Held because the project owner has no plan. It is sent, with the others held, as soon as Pro starts."</div> }.into_any()
                                } else if let Some(error) = last_error.clone().filter(|_| status != "delivered") {
                                    view! { <div class="banner err" role="status">{error}</div> }.into_any()
                                } else {
                                    ().into_any()
                                }}
                                <section class="drawer-s" aria-label="Request">
                                    <h3>"Request"</h3>
                                    {match request.clone() {
                                        Some(DeliveryRequest::Object(request)) => {
                                            let headers = request.headers.iter().map(|header| view! {
                                                <tr><th scope="row">{header.name.clone()}</th><td class="mono">{header.value.clone()}</td></tr>
                                            }).collect_view();
                                            view! {
                                                <>
                                                    <p class="mono drawer-url"><b>{request.method.clone()}</b>" "{request.url.clone()}</p>
                                                    <table class="compact drawer-headers"><tbody>{headers}</tbody></table>
                                                    <CodeBlock label="Body".to_string() code=webhooks_lib::pretty(&request.body) />
                                                </>
                                            }.into_any()
                                        }
                                        Some(DeliveryRequest::Text(text)) => view! {
                                            <>
                                                {(!text.is_empty()).then(|| view! { <p class="mono drawer-url">{text.clone()}</p> })}
                                                <CodeBlock label="Body".to_string() code=request_body.clone().map(|body| webhooks_lib::pretty(&body)).unwrap_or_else(|| "(nothing sent yet)".to_string()) />
                                            </>
                                        }.into_any(),
                                        None => view! {
                                            <CodeBlock label="Body".to_string() code=request_body.clone().map(|body| webhooks_lib::pretty(&body)).unwrap_or_else(|| "(nothing sent yet)".to_string()) />
                                        }.into_any(),
                                    }}
                                </section>
                                <section class="drawer-s" aria-label="Attempts">
                                    <h3>"Attempts"</h3>
                                    {if attempts_log.is_empty() {
                                        let message = if attempts > 0 { format!("Attempt details are kept for {attempts_kept} days.") } else { "Not sent yet.".to_string() };
                                        view! { <p class="subtle" style="margin: 0;">{message}</p> }.into_any()
                                    } else {
                                        let attempts_count = attempts_log.len();
                                        let note = (attempts_count < attempts as usize || attempts_count >= 10).then(|| view! {
                                            <p class="subtle" style="margin: 0;">"The latest 10 attempts of the last "{attempts_kept}" days are kept."</p>
                                        });
                                        let request_text = match request.clone() { Some(DeliveryRequest::Text(text)) => Some(text), _ => None };
                                        let items = attempts_log.iter().rev().enumerate().map(|(index, attempt)| {
                                            let number = attempts_count - index;
                                            let ok = attempt.response_status.map(|status| (200.0..300.0).contains(&status)).unwrap_or(false);
                                            let status_label = attempt.response_status.map(|status| format!("HTTP {status:.0}")).unwrap_or_else(|| "No answer".to_string());
                                            let tone = if ok { "up" } else { "down" };
                                            let ms = attempt.response_ms.map(|ms| format!("{ms:.0} ms")).unwrap_or_default();
                                            let error = attempt.error.clone().filter(|error| attempt.response_status.map(|status| error != &format!("HTTP {status:.0}")).unwrap_or(true));
                                            let request_mismatch = attempt.request.clone().filter(|request| request_text.as_ref() != Some(request));
                                            view! {
                                                <li>
                                                    <div class="hrow" style="flex-wrap: wrap; gap: 8px;">
                                                        <b>{format!("Attempt {number}")}</b>
                                                        <Tag tone=tone>{status_label}</Tag>
                                                        <span class="subtle mono">{ms}</span>
                                                        <span class="subtle" title=fmt::date_time(attempt.attempted_at)>{fmt::date_time(attempt.attempted_at)}</span>
                                                    </div>
                                                    {error.map(|error| view! { <p class="drawer-err">{error}</p> })}
                                                    {request_mismatch.map(|request| view! { <p class="mono subtle drawer-url">{request}</p> })}
                                                    {attempt.signature.clone().map(|signature| view! { <p class="mono subtle drawer-url">"X-RevenueCat-Webhook-Signature: "{signature}</p> })}
                                                    <CodeBlock label="Response body (first 4 KB)".to_string() code=attempt.response_body.clone().map(|body| webhooks_lib::pretty(&body)).unwrap_or_else(|| "(empty)".to_string()) />
                                                </li>
                                            }
                                        }).collect_view();
                                        view! { <>{note}<ol class="drawer-attempts">{items}</ol></> }.into_any()
                                    }}
                                </section>
                            </>
                        }.into_any()
                    })}
                    {move || (detail.get().is_none() && forbidden.get()).then(|| view! {
                        <div class="banner" role="status">"Only Admins and Developers can see what was sent and the answers, because they can hold customer data."</div>
                    })}
                    {move || (detail.get().is_none() && error.get().is_some() && !forbidden.get()).then(|| view! {
                        <div class="banner err" role="alert">{error.get().unwrap_or_default()}</div>
                    })}
                    {move || loading.get().then(|| view! { <p class="subtle">"Loading the delivery…"</p> })}
                </div>
                <div class="drawer-f">
                    {move || detail.get().and_then(|detail| detail.curl).map(|curl| {
                        let copy = move |_| {
                            if let Some(window) = web_sys::window() {
                                let _ = window.navigator().clipboard().write_text(&curl);
                            }
                        };
                        view! { <button type="button" class="btn btn-line" on:click=copy><Icon name="copy" />"Copy as cURL"</button> }
                    })}
                    {move || detail.get().filter(can_retry).map(|_| view! {
                        <button type="button" class="btn btn-dark" disabled=move || retrying.get() on:click=move |_| retry.run(())><Icon name="refresh" />{move || if retrying.get() { "Retrying…" } else { "Retry now" }}</button>
                    })}
                    <button type="button" class="btn btn-line" on:click=move |_| on_close.run(())>"Done"</button>
                </div>
            </aside>
        </div>
    }
}

fn can_retry(detail: &DeliveryDetail) -> bool {
    detail.status != "delivered"
        && detail.status != "held"
        && !(detail.status == "pending"
            && detail.next_attempt_at.unwrap_or(0.0) <= js_sys::Date::now())
}

/// The New form is a later block; the Add webhook button keeps React's link and this route sends it
/// back to the list instead of matching the detail page with the id "new".
#[component]
pub fn WebhookNewFallback() -> impl IntoView {
    let params = use_params_map();
    let navigate = use_navigate();
    let project = params.read().get("id").unwrap_or_default();
    Effect::new(move |_| {
        navigate(
            &format!("/projects/{project}/integrations/webhooks"),
            NavigateOptions {
                replace: true,
                ..Default::default()
            },
        );
    });
    ().into_any()
}

/// The Edit form is a later block; the Edit link returns to the delivery log it came from.
#[component]
pub fn WebhookEditFallback() -> impl IntoView {
    let params = use_params_map();
    let navigate = use_navigate();
    let read = params.read();
    let project = read.get("id").unwrap_or_default();
    let webhook = read.get("webhook_id").unwrap_or_default();
    drop(read);
    Effect::new(move |_| {
        navigate(
            &format!("/projects/{project}/integrations/webhooks/{webhook}"),
            NavigateOptions {
                replace: true,
                ..Default::default()
            },
        );
    });
    ().into_any()
}
