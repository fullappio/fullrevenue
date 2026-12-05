//! AI features tab, ported from `apps/dashboard/src/pages/ai/AiFeaturesTab.tsx`:
//! `GET …/ai` for the access setting, the role limit, the configured model and today's usage;
//! `POST …/ai/settings` changes the access for admins.

use leptos::prelude::*;
use wasm_bindgen_futures::spawn_local;

use crate::api;
use crate::fmt;
use crate::pages::settings_lib::base;

#[derive(Clone, Debug, Default, serde::Deserialize)]
struct Usage {
    #[serde(default)]
    user: UsageRow,
    #[serde(default)]
    project: UsageRow,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
struct UsageRow {
    #[serde(default)]
    turns: f64,
    #[serde(default)]
    tokens: f64,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
struct Caps {
    #[serde(default, rename = "userTurnsPerDay")]
    user_turns_per_day: f64,
    #[serde(default, rename = "userTokensPerDay")]
    user_tokens_per_day: f64,
    #[serde(default, rename = "projectTurnsPerDay")]
    project_turns_per_day: f64,
    #[serde(default, rename = "projectTokensPerDay")]
    project_tokens_per_day: f64,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
struct AiStatus {
    #[serde(default)]
    configured: bool,
    #[serde(default)]
    provider: Option<String>,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    runtime: String,
    #[serde(default)]
    access: String,
    #[serde(default)]
    role: String,
    #[serde(default)]
    can_write: bool,
    #[serde(default)]
    reason: Option<String>,
    #[serde(default)]
    usage: Option<Usage>,
    #[serde(default)]
    caps: Caps,
}

const OPTIONS: &[(&str, &str, &str)] = &[
    ("read_write", "Read and write with permission", "FullRevenue AI reads metrics, charts, customers and the catalog, and can grant access, create products, change offerings and experiments and replay webhooks. Every change shows an Approve and Deny card first, and is recorded in the audit log."),
    ("read_only", "Read only", "FullRevenue AI answers questions from your data but cannot change anything."),
    ("disabled", "Disabled", "Nobody in this project can use FullRevenue AI. Existing conversations are kept."),
];

#[component]
pub fn AiFeaturesTab(project_id: String) -> impl IntoView {
    let status = RwSignal::new(None::<AiStatus>);
    let error = RwSignal::new(false);
    let choice = RwSignal::new(None::<String>);
    let saving = RwSignal::new(false);
    let project_for_load = project_id.clone();
    Effect::new(move |_| {
        let path = project_for_load.clone();
        spawn_local(async move {
            match api::get::<AiStatus>(&format!("{}/ai", base(&path))).await {
                Ok(answer) => status.set(Some(answer)),
                Err(_) => error.set(true),
            }
        });
    });
    let project_for_save = project_id.clone();
    let set_access = Callback::new(move |access: String| {
        if saving.get_untracked() {
            return;
        }
        choice.set(Some(access.clone()));
        saving.set(true);
        let path = project_for_save.clone();
        spawn_local(async move {
            match api::post::<serde_json::Value, _>(
                &format!("{}/ai/settings", base(&path)),
                &serde_json::json!({ "access": access }),
            )
            .await
            {
                Ok(_) => {
                    if let Ok(answer) = api::get::<AiStatus>(&format!("{}/ai", base(&path))).await {
                        status.set(Some(answer));
                    }
                    choice.set(None);
                }
                Err(_) => {
                    choice.set(None);
                }
            }
            saving.set(false);
        });
    });

    view! {
        {move || (status.get().is_none() && !error.get()).then(|| view! { <div class="panel pb subtle">"Loading…"</div> })}
        {move || (error.get() && status.get().is_none()).then(|| view! {
            <div class="banner err" role="alert">"The AI settings could not be loaded."</div>
        })}
        {move || status.get().map(|status| {
            let effective = choice.get().unwrap_or_else(|| status.access.clone());
            let admin = status.role == "admin";
            let role_reason = if status.can_write { "You can approve changes.".to_string() } else { status.reason.clone().unwrap_or_default() };
            let model = if status.configured {
                let provider = status.provider.clone().unwrap_or_default();
                let model = status.model.clone().unwrap_or_default();
                let runtime = if status.runtime == "durable_object" { "in Durable Objects (FullRevenue Cloud)" } else { "on this server (Postgres)" };
                view! {
                    <p>"Model: "<span class="mono">{format!("{provider} · {model}")}</span>" · conversations run "{runtime}"."</p>
                }.into_any()
            } else {
                view! {
                    <p>"No model is configured on this server. Set "<code>"ANTHROPIC_API_KEY"</code>" or "<code>"OPENAI_API_KEY"</code>" and restart."</p>
                }.into_any()
            };
            let project = project_id.clone();
            let usage = status.usage.clone();
            let caps = status.caps.clone();
            view! {
                <div class="stack" data-testid="ai-features">
                    <section class="panel">
                        <div class="ph"><b>"What FullRevenue AI may do in this project"</b></div>
                        <div class="pb stack">
                            <div class="ai-options" role="radiogroup" aria-label="FullRevenue AI access">
                                {OPTIONS.iter().map(|(value, label, text)| {
                                    let on = effective == *value;
                                    let value = *value;
                                    view! {
                                        <label class=format!("ai-option{}{}", if on { " on" } else { "" }, if admin { "" } else { " ro" })>
                                            <input type="radio" name="ai-access" value=value checked=on disabled=!admin || saving.get() on:change=move |_| set_access.run(value.to_string()) />
                                            <span class="b"><b>{*label}</b><span>{*text}</span></span>
                                        </label>
                                    }
                                }).collect_view()}
                            </div>
                            {(!admin).then(|| view! { <p class="section-sub">"Only project admins can change this."</p> })}
                        </div>
                    </section>
                    <section class="panel">
                        <div class="ph"><b>"Limited by role"</b></div>
                        <div class="pb">
                            <table class="tbl">
                                <tbody>
                                    <tr><td><b>"Admin"</b></td><td>"Everything the setting allows."</td></tr>
                                    <tr><td><b>"Developer"</b></td><td>"Everything the setting allows."</td></tr>
                                    <tr><td><b>"Viewer"</b></td><td>"Read only, whatever the setting."</td></tr>
                                </tbody>
                            </table>
                            <p class="section-sub">"Your role: "<b>{status.role.clone()}</b>". "{role_reason}</p>
                        </div>
                    </section>
                    <section class="panel">
                        <div class="ph"><b>"Model and usage"</b></div>
                        <div class="pb stack">
                            {model}
                            {usage.map(|usage| view! {
                                <table class="tbl">
                                    <thead><tr><th>"Today (UTC)"</th><th class="num">"Questions"</th><th class="num">"Tokens"</th></tr></thead>
                                    <tbody>
                                        <tr><td>"You"</td><td class="num">{format!("{} / {}", fmt::int(usage.user.turns), fmt::int(caps.user_turns_per_day))}</td><td class="num">{format!("{} / {}", fmt::int(usage.user.tokens), fmt::int(caps.user_tokens_per_day))}</td></tr>
                                        <tr><td>"This project"</td><td class="num">{format!("{} / {}", fmt::int(usage.project.turns), fmt::int(caps.project_turns_per_day))}</td><td class="num">{format!("{} / {}", fmt::int(usage.project.tokens), fmt::int(caps.project_tokens_per_day))}</td></tr>
                                    </tbody>
                                </table>
                            })}
                            <p class="section-sub">"Changes the assistant makes show in "<a class="ul" href=format!("/projects/{project}/settings/audit-logs")>"Audit logs"</a>" as \"FullRevenue AI on behalf of\" the person who approved them."</p>
                        </div>
                    </section>
                </div>
            }
        })}
    }
}
