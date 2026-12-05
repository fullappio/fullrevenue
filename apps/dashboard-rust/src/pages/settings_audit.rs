//! Audit logs tab, ported from `apps/dashboard/src/pages/setup/AuditLogs.tsx`:
//! `GET …/audit_logs?limit=50[&start_date=][&end_date=][&starting_after=]`, the From/To date fields,
//! the table of who changed what, and Load more.

use leptos::prelude::*;
use wasm_bindgen_futures::spawn_local;

use crate::api;
use crate::components::icons::Icon;
use crate::components::ui::{EmptyState, Tag};
use crate::fmt;
use crate::pages::catalog::Page;
use crate::pages::settings_lib::base;

#[derive(Clone, Debug, Default, serde::Deserialize)]
struct Log {
    #[serde(default)]
    action_type: String,
    #[serde(default)]
    target_type: String,
    #[serde(default)]
    target_identifier: String,
    #[serde(default)]
    actor_type: String,
    #[serde(default)]
    actor_identifier: String,
    #[serde(default)]
    occurred_at: f64,
    #[serde(default)]
    additional_data: serde_json::Value,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
struct Collaborator {
    #[serde(default)]
    id: String,
    #[serde(default)]
    email: String,
}

fn actor_label(actor: &str) -> String {
    match actor {
        "assistant" => "FullRevenue AI".to_string(),
        "user" => "Dashboard user".to_string(),
        "api_key" => "API key".to_string(),
        "oauth_client" => "AI assistant (OAuth)".to_string(),
        "system" => "System".to_string(),
        "service_account" => "Service account".to_string(),
        other => other.to_string(),
    }
}

fn action_label(action: &str) -> String {
    let text = action.replace('_', " ");
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

#[component]
pub fn AuditLogsTab(project_id: String) -> impl IntoView {
    let from = RwSignal::new(String::new());
    let to = RwSignal::new(String::new());
    let rows = RwSignal::new(Vec::<Log>::new());
    let next = RwSignal::new(None::<String>);
    let loading = RwSignal::new(true);
    let loading_more = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let people = RwSignal::new(Vec::<Collaborator>::new());

    let project_for_people = project_id.clone();
    Effect::new(move |_| {
        let path = project_for_people.clone();
        spawn_local(async move {
            if let Ok(page) =
                api::get::<Page<Collaborator>>(&format!("{}/collaborators", base(&path))).await
            {
                people.set(page.items);
            }
        });
    });

    let project_for_load = project_id.clone();
    Effect::new(move |_| {
        let from = from.get();
        let to = to.get();
        loading.set(true);
        error.set(None);
        next.set(None);
        let mut url = format!("{}/audit_logs?limit=50", base(&project_for_load));
        if !from.is_empty() {
            url.push_str(&format!("&start_date={from}"));
        }
        if !to.is_empty() {
            url.push_str(&format!("&end_date={to}"));
        }
        spawn_local(async move {
            match api::get::<Page<Log>>(&url).await {
                Ok(page) => {
                    rows.set(page.items);
                    next.set(page.next_page);
                }
                Err(failure) => error.set(Some(failure.message)),
            }
            loading.set(false);
        });
    });

    let load_more = Callback::new(move |()| {
        let Some(url) = next.get_untracked() else {
            return;
        };
        loading_more.set(true);
        spawn_local(async move {
            match api::get::<Page<Log>>(&url).await {
                Ok(page) => {
                    rows.update(|rows| rows.extend(page.items));
                    next.set(page.next_page);
                }
                Err(failure) => error.set(Some(failure.message)),
            }
            loading_more.set(false);
        });
    });

    let email_of = move |id: &str| {
        people
            .get()
            .into_iter()
            .find(|person| person.id == id)
            .map(|person| person.email)
    };
    view! {
        <div class="panel pb" style="display: flex; flex-direction: column; gap: 14px;">
            <div style="display: flex; gap: 12px; align-items: end; flex-wrap: wrap;">
                <div class="field">
                    <label for="al-from">"From"</label>
                    <DateField id="al-from".to_string() label="From".to_string() value=from />
                </div>
                <div class="field">
                    <label for="al-to">"To"</label>
                    <DateField id="al-to".to_string() label="To".to_string() value=to />
                </div>
                {move || (!from.get().is_empty() || !to.get().is_empty()).then(|| view! {
                    <button type="button" class="btn btn-line" on:click=move |_| { from.set(String::new()); to.set(String::new()); }>"Clear"</button>
                })}
            </div>
            {move || error.get().map(|message| view! {
                <div class="banner err" role="alert">"The audit log could not be loaded: "{message}</div>
            })}
            {move || (loading.get() && error.get().is_none()).then(|| view! { <div class="subtle">"Loading…"</div> })}
            {move || (!loading.get() && error.get().is_none() && rows.get().is_empty()).then(|| view! {
                <EmptyState title="No changes recorded" text="Every successful change made through the dashboard, an API key or an AI assistant shows up here with who made it." />
            })}
            {move || (!loading.get() && !rows.get().is_empty()).then(|| {
                let body = rows.get().into_iter().map(|row| {
                    let when = fmt::date_time(row.occurred_at);
                    let when_title = when.clone();
                    let what = action_label(&row.action_type);
                    let target_type = row.target_type.replace('_', " ");
                    let who = if row.actor_type == "assistant" {
                        let mut display = row.additional_data.get("actor_display").and_then(|value| value.as_str()).unwrap_or("").to_string();
                        if let Some(stripped) = display.strip_prefix("assistant on behalf of ") {
                            display = stripped.to_string();
                        }
                        if display.is_empty() {
                            display = row.actor_identifier.clone();
                        }
                        view! {
                            <>
                                <Tag tone="gold">"FullRevenue AI"</Tag>
                                <span class="cellsub">"on behalf of "<code>{display}</code></span>
                            </>
                        }.into_any()
                    } else {
                        let email = if row.actor_type == "user" { email_of(&row.actor_identifier) } else { None };
                        let subtitle = match email {
                            Some(email) => view! { <span title=row.actor_identifier.clone()>{email}</span> }.into_any(),
                            None => view! { <code>{row.actor_identifier.clone()}</code> }.into_any(),
                        };
                        view! {
                            <>
                                <Tag tone=if row.actor_type == "oauth_client" { "gold" } else { "muted" }>{actor_label(&row.actor_type)}</Tag>
                                <span class="cellsub">{subtitle}</span>
                            </>
                        }.into_any()
                    };
                    view! {
                        <tr>
                            <td class=" "><span title=when_title>{when}</span></td>
                            <td class=" w2">{what}</td>
                            <td class=" w2"><code>{row.target_identifier.clone()}</code><span class="cellsub">{target_type}</span></td>
                            <td class=" w2">{who}</td>
                        </tr>
                    }
                }).collect_view();
                view! {
                    <div class="panel tbl">
                        <table>
                            <thead><tr><th>"When"</th><th class="w2">"What"</th><th class="w2">"Target"</th><th class="w2">"Who"</th></tr></thead>
                            <tbody>{body}</tbody>
                        </table>
                    </div>
                }
            })}
            {move || (!loading.get() && next.get().is_some()).then(|| view! {
                <button type="button" class="btn btn-line" disabled=move || loading_more.get() on:click=move |_| load_more.run(())>
                    {move || if loading_more.get() { "Loading…" } else { "Load more" }}
                </button>
            })}
        </div>
    }
}

#[component]
pub fn DateField(id: String, label: String, value: RwSignal<String>) -> impl IntoView {
    let text = RwSignal::new(value.get_untracked());
    Effect::new(move |_| {
        let next = value.get();
        if text.get_untracked() != next {
            text.set(next);
        }
    });
    let valid = |text: &str| {
        text.is_empty()
            || (text.len() == 10
                && text.as_bytes().get(4) == Some(&b'-')
                && text.as_bytes().get(7) == Some(&b'-')
                && text
                    .chars()
                    .enumerate()
                    .all(|(index, ch)| matches!(index, 4 | 7) || ch.is_ascii_digit()))
    };
    let change = move |event| {
        let next = event_target_value(&event);
        text.set(next.clone());
        if valid(&next) {
            value.set(next);
        }
    };
    let blur = move |_| {
        if !valid(&text.get_untracked()) {
            text.set(value.get_untracked());
        }
    };
    let aria = format!("Choose {label}");
    view! {
        <span class="datefield">
            <input id=id.clone() class="input mono" aria-label=label placeholder="YYYY-MM-DD" maxlength="10" prop:value=move || text.get() on:input=change on:blur=blur />
            <button type="button" class="ib df-open" aria-label=aria aria-haspopup="dialog" aria-expanded="false"><Icon name="calendar" /></button>
        </span>
    }
}
