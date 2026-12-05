//! Lifecycle / Support, ported from `apps/dashboard/src/pages/lifecycle/Support.tsx`: the help-desk
//! cards and endpoint, the Customer Center ticket settings and the ticket list.

use leptos::prelude::*;
use leptos_router::hooks::{use_navigate, use_params_map};
use leptos_router::NavigateOptions;
use wasm_bindgen_futures::spawn_local;

use crate::components::ui::{PageHead, Tag};
use crate::pages::lifecycle_lib::{relative, SupportTicket};
use crate::pages::lifecycle_ui::{Segmented, Tabs};
use crate::pages::settings_bits::CodeBlock;
use crate::pages::setup_lib::api_origin;
use crate::pages::shell::Shell;

const GUIDE: &str = "https://github.com/fullappio/fullrevenue/blob/main/apps/site-rust/static/docs/guides/support-integrations.md";

#[component]
pub fn SupportPage() -> impl IntoView {
    let params = use_params_map();
    view! {
        {move || {
            let id = params.read().get("id").unwrap_or_default();
            view! { <Support project_id=id /> }
        }}
    }
}

#[component]
fn Support(project_id: String) -> impl IntoView {
    let tab = RwSignal::new(query_tab());
    let navigate = use_navigate();
    let project_for_shell = project_id.clone();
    let project_for_tabs = project_id.clone();
    let navigate_for_tabs = navigate.clone();
    let go = Callback::new(move |next: String| {
        tab.set(next.clone());
        navigate_for_tabs(
            &format!("/projects/{project_for_tabs}/lifecycle/support?tab={next}"),
            NavigateOptions {
                replace: true,
                ..Default::default()
            },
        );
    });
    let active = Signal::derive(move || tab.get());
    let project_for_integrations = project_id.clone();
    let project_for_settings = project_id.clone();
    let project_for_tickets = project_id.clone();

    view! {
        <Shell title="Support" project_id=project_for_shell>
            <div class="page">
                <PageHead title="Support" sub="Give your support team each customer's subscription details, and receive the tickets customers send from the Customer Center." />
                <Tabs
                    label="Support".to_string()
                    id_base="support".to_string()
                    value=active
                    tabs=vec![
                        ("integrations".to_string(), "Integrations".to_string()),
                        ("customer_center".to_string(), "Customer Center".to_string()),
                        ("tickets".to_string(), "Tickets".to_string()),
                    ]
                    on_change=go
                />
                <div role="tabpanel" id=move || format!("support-{}-panel", active.get()) aria-labelledby=move || format!("support-{}", active.get()) class="stack">
                    {move || match active.get().as_str() {
                        "customer_center" => view! { <SupportSettings project_id=project_for_settings.clone() /> }.into_any(),
                        "tickets" => view! { <Tickets project_id=project_for_tickets.clone() /> }.into_any(),
                        _ => view! { <Integrations project_id=project_for_integrations.clone() /> }.into_any(),
                    }}
                </div>
            </div>
        </Shell>
    }
}

fn query_tab() -> String {
    let search = web_sys::window()
        .and_then(|window| window.location().search().ok())
        .unwrap_or_default();
    let raw = search
        .trim_start_matches('?')
        .split('&')
        .find_map(|part| part.strip_prefix("tab="))
        .unwrap_or("");
    if raw == "customer_center" || raw == "tickets" {
        raw.to_string()
    } else if search.contains("ticket=") {
        "tickets".to_string()
    } else {
        "integrations".to_string()
    }
}

#[component]
fn Integrations(project_id: String) -> impl IntoView {
    let origin = api_origin();
    let curl = format!(
        "# By email: what Intercom and Zendesk know about a customer\ncurl \"{origin}/v2/projects/{project_id}/support_summaries?email=jane%40example.com\" \\\n  -H \"Authorization: Bearer $FULLREVENUE_SECRET_KEY\"\n\n# By app user ID\ncurl \"{origin}/v2/projects/{project_id}/customers/USER_ID/support_summary\" \\\n  -H \"Authorization: Bearer $FULLREVENUE_SECRET_KEY\""
    );
    view! {
        <>
            <p class="section-sub">"Show a customer's subscription status, entitlements, total spent, refunds and open tickets next to the conversation in your help desk."</p>
            <div class="cards">
                <div class="card">
                    <div class="card-h"><span class="mono-tile">"IC"</span><b>"Intercom"</b></div>
                    <p>"Subscription data in the Intercom inbox: status, plan, renewal date, total spent and a link to the customer in FullRevenue, looked up by the contact's email."</p>
                    <a class="btn btn-line" style="align-self: flex-start" href=GUIDE target="_blank" rel="noreferrer">"Read the guide"</a>
                </div>
                <div class="card">
                    <div class="card-h"><span class="mono-tile">"ZD"</span><b>"Zendesk"</b></div>
                    <p>"A ticket sidebar app that shows the requester's entitlements, subscriptions, refunds and open Customer Center tickets."</p>
                    <a class="btn btn-line" style="align-self: flex-start" href=GUIDE target="_blank" rel="noreferrer">"Read the guide"</a>
                </div>
            </div>
            <section class="panel">
                <div class="ph"><b>"Help desk endpoint"</b></div>
                <div class="pb">
                    <div class="stack tight">
                        <p class="section-sub">"Both integrations call this endpoint with a secret API key that has the "<code>"customer_information:customers:read"</code>" permission. "<a class="link-u" href=format!("/projects/{project_id}/api-keys")>"Create a key"</a>". Never put the key in an app."</p>
                        <CodeBlock label="Support summary".to_string() code=curl />
                    </div>
                </div>
            </section>
        </>
    }
}

#[component]
fn SupportSettings(project_id: String) -> impl IntoView {
    let email = RwSignal::new(String::new());
    let allow = RwSignal::new(true);
    let who = RwSignal::new("all".to_string());
    let overrides = RwSignal::new(serde_json::Value::Null);
    let original_support = RwSignal::new(serde_json::Value::Null);
    let loaded = RwSignal::new(false);
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let project_for_load = project_id.clone();
    Effect::new(move |_| {
        let project = project_for_load.clone();
        spawn_local(async move {
            if let Ok(answer) = crate::api::get::<serde_json::Value>(&format!(
                "/v2/projects/{project}/customer_center_config"
            ))
            .await
            {
                let support = answer
                    .get("config")
                    .and_then(|config| config.get("support"))
                    .cloned()
                    .unwrap_or(serde_json::Value::Null);
                email.set(
                    support
                        .get("email")
                        .and_then(|value| value.as_str())
                        .unwrap_or("")
                        .to_string(),
                );
                if let Some(tickets) = support.get("support_tickets") {
                    allow.set(
                        tickets
                            .get("allow_creation")
                            .and_then(|value| value.as_bool())
                            .unwrap_or(true),
                    );
                    who.set(
                        tickets
                            .get("customer_type")
                            .and_then(|value| value.as_str())
                            .unwrap_or("all")
                            .to_string(),
                    );
                }
                overrides.set(
                    answer
                        .get("overrides")
                        .cloned()
                        .unwrap_or(serde_json::Value::Null),
                );
                loaded.set(true);
            }
        });
    });
    let project_for_save = project_id.clone();
    let save = Callback::new(move |_| {
        let value = email.get_untracked().trim().to_string();
        if !value.contains('@') {
            error.set(Some(
                "Enter the email address tickets should go to.".to_string(),
            ));
            return;
        }
        busy.set(true);
        error.set(None);
        let project = project_for_save.clone();
        let mut body = overrides.get_untracked();
        if !body.is_object() {
            body = serde_json::json!({});
        }
        let mut support = original_support.get_untracked();
        if !support.is_object() {
            support = serde_json::json!({});
        }
        support["email"] = serde_json::json!(value);
        let details = support
            .get("support_tickets")
            .and_then(|tickets| tickets.get("customer_details"))
            .cloned()
            .unwrap_or_else(|| serde_json::json!({}));
        support["support_tickets"] = serde_json::json!({
            "allow_creation": allow.get_untracked(),
            "customer_type": who.get_untracked(),
            "customer_details": details,
        });
        body["support"] = support;
        spawn_local(async move {
            match crate::api::post::<serde_json::Value, _>(
                &format!("/v2/projects/{project}/customer_center_config"),
                &serde_json::json!({ "customer_center": body }),
            )
            .await
            {
                Ok(_) => busy.set(false),
                Err(failure) => {
                    error.set(Some(failure.message));
                    busy.set(false);
                }
            }
        });
    });
    view! {
        {move || (!loaded.get()).then(|| view! { <div class="panel pb" aria-busy="true"><span class="sk line"></span></div> })}
        {move || loaded.get().then(|| view! {
            <form class="panel pb stack" on:submit=move |event| { event.prevent_default(); save.run(()); } novalidate=true style="max-width: 880px">
                <div class="field">
                    <label for="sup-email">"Support email"</label>
                    <input id="sup-email" class="input" type="email" style="max-width: 420px" prop:value=move || email.get() on:input=move |event| email.set(event_target_value(&event)) />
                    <span class="hint">"Tickets are emailed here, with Reply-To set to the customer. The Contact support button in the Customer Center uses it too."</span>
                </div>
                <label class="check"><input type="checkbox" prop:checked=move || allow.get() on:change=move |event| allow.set(event_target_checked(&event)) /><span><b>"Let customers create tickets"</b><small>"The Customer Center shows a form instead of opening the customer's mail app. FullRevenue stores each ticket and emails it to you."</small></span></label>
                <div class="field">
                    <label for="sup-who">"Who can create tickets"</label>
                    <select id="sup-who" class="select" style="max-width: 420px" disabled=move || !allow.get() prop:value=move || who.get() on:change=move |event| who.set(event_target_value(&event))>
                        <option value="all">"All customers"</option>
                        <option value="active">"Customers with an active subscription"</option>
                        <option value="not_active">"Customers without an active subscription"</option>
                        <option value="none">"Nobody"</option>
                    </select>
                </div>
                <fieldset class="cond-g" style="align-items: stretch" disabled=move || !allow.get()>
                    <legend>"Customer details in the ticket email"</legend>
                    <div class="checks">
                        {TICKET_DETAILS.iter().map(|(_key, label)| view! {
                            <label class="check"><input type="checkbox" prop:checked=true /><span><b>{*label}</b></span></label>
                        }).collect_view()}
                    </div>
                </fieldset>
                {move || error.get().map(|message| view! { <div class="banner err" role="alert">{message}</div> })}
                <div class="hrow"><button type="submit" class="btn btn-dark" disabled=move || busy.get()>{move || if busy.get() { "Saving…" } else { "Save" }}</button><a class="btn btn-ghost" href=format!("/projects/{project_id}/lifecycle/customer-center")>"All Customer Center settings"</a></div>
            </form>
        })}
    }
}

const TICKET_DETAILS: &[(&str, &str)] = &[
    ("appUserId", "App user ID"),
    ("activeEntitlements", "Active entitlements"),
    ("country", "Country"),
    ("lastSeenAppVersion", "App version"),
    ("totalSpent", "Total spent"),
    ("userSince", "Customer since"),
    ("lastOpened", "Last opened"),
    ("deviceVersion", "Device"),
    ("email", "Email on file"),
    ("ipAddress", "IP address"),
    ("idfa", "IDFA"),
    ("idfv", "IDFV"),
    ("attConsent", "Tracking consent (ATT)"),
];

#[component]
fn Tickets(project_id: String) -> impl IntoView {
    let status = RwSignal::new("open".to_string());
    let tickets = RwSignal::new(Vec::<SupportTicket>::new());
    let loaded = RwSignal::new(false);
    let reload = RwSignal::new(0_u32);
    let project_for_load = project_id.clone();
    Effect::new(move |_| {
        let _ = reload.get();
        let project = project_for_load.clone();
        let current = status.get();
        loaded.set(false);
        spawn_local(async move {
            if let Ok(page) = crate::api::get::<crate::pages::catalog::Page<SupportTicket>>(
                &format!("/v2/projects/{project}/support_tickets?status={current}&limit=100"),
            )
            .await
            {
                tickets.set(page.items);
                loaded.set(true);
            }
        });
    });
    let project_for_action = project_id.clone();
    view! {
        <div class="hrow between">
            <Segmented label="Ticket status".to_string() value=Signal::derive(move || status.get()) options=vec![("open".to_string(),"Open".to_string()),("closed".to_string(),"Closed".to_string()),("all".to_string(),"All".to_string())] on_change=Callback::new(move |value| status.set(value)) />
            <span class="subtle" style="font-size: 12px">"Customers send tickets from the Customer Center in your app."</span>
        </div>
        {move || (!loaded.get()).then(|| view! { <div class="panel pb" aria-busy="true"><span class="sk line"></span></div> })}
        {move || loaded.get().then(|| view! {
            <div class="panel tbl">
                <table>
                    <thead><tr><th>"Date"</th><th>"Customer"</th><th>"Message"</th><th>"Emailed to"</th><th>"Status"</th><th></th></tr></thead>
                    <tbody>
                        {tickets.get().into_iter().map(|ticket| {
                            let id = ticket.id.clone();
                            let project = project_for_action.clone();
                            let status = ticket.status.clone();
                            let is_open = status == "open";
                            let next = if is_open { "closed" } else { "open" };
                            let next_for_click = next.to_string();
                            view! {
                                <tr>
                                    <td><span class="subtle" title=crate::fmt::date_time(ticket.created_at)>{relative(Some(ticket.created_at))}</span></td>
                                    <td><span>{ticket.customer_email.clone()}<span class="cellsub"><a class="mono" style="font-size: 12px" href=format!("/projects/{project}/customers/{}", crate::fmt::encode_uri_component(&ticket.app_user_id))>{ticket.app_user_id.clone()}</a></span></span></td>
                                    <td class="wrap"><span class="excerpt">{ticket.description.clone()}</span></td>
                                    <td>{ticket.emailed_to.clone().map(|value| view! { <span class="muted">{value}</span> }.into_any()).unwrap_or_else(|| view! { <span class="subtle" title="No support email was set">"—"</span> }.into_any())}</td>
                                    <td><Tag tone=if is_open { "info" } else { "muted" }>{if is_open { "Open" } else { "Closed" }}</Tag></td>
                                    <td class="amt"><button type="button" class="btn btn-line" on:click=move |_| {
                                        let project = project.clone();
                                        let id = id.clone();
                                        let next = next_for_click.clone();
                                        spawn_local(async move {
                                            let _ = crate::api::post::<serde_json::Value, _>(&format!("/v2/projects/{project}/support_tickets/{}", crate::fmt::encode_uri_component(&id)), &serde_json::json!({ "status": next })).await;
                                            reload.update(|value| *value += 1);
                                        });
                                    }>{if is_open { "Close" } else { "Reopen" }}</button></td>
                                </tr>
                            }
                        }).collect_view()}
                    </tbody>
                </table>
            </div>
        })}
    }
}
