//! Account → Notifications, ported from `apps/dashboard/src/pages/account/Notifications.tsx`:
//! account-wide alert emails and the per-project performance email matrix.

use leptos::prelude::*;
use wasm_bindgen_futures::spawn_local;

use crate::api;
use crate::components::ui::Tag;
use crate::pages::account_lib::{error_text, NotificationSettings, ProjectNotification, WEEKDAYS};
use crate::pages::account_ui::{AccountLayout, Row, Section};
use crate::pages::settings_ui::Switch;
use crate::session::Session;

#[component]
pub fn AccountNotificationsPage() -> impl IntoView {
    let session = expect_context::<Session>();
    view! {
        <AccountLayout section="notifications">
            {move || {
                session
                    .me
                    .get()
                    .map(|me| {
                        view! {
                            <Alerts me=me.clone() />
                            {me
                                .account
                                .as_ref()
                                .map(|account| account.edition == "cloud")
                                .unwrap_or(false)
                                .then(|| view! { <Product /> })}
                            <Performance week=WEEKDAYS[me.user.preferences.as_ref().map(|preferences| preferences.week_start).unwrap_or(1).clamp(0, 6) as usize] />
                        }
                    })
            }}
        </AccountLayout>
    }
}

fn set_flag(key: &'static str, value: bool, local: RwSignal<bool>) {
    let session = expect_context::<Session>();
    local.set(value);
    spawn_local(async move {
        let body = serde_json::json!({ key: value });
        if let Err(failure) = api::post::<crate::api::UserResponse, _>("/auth/me", &body).await {
            local.set(!value);
            web_sys::console::warn_1(&error_text(&failure).into());
        } else if let Ok(me) = api::get::<crate::api::Me>("/auth/me").await {
            session.set_me(me);
        }
    });
}

#[component]
fn Alerts(me: crate::api::Me) -> impl IntoView {
    let alert = RwSignal::new(me.user.alert_emails);
    let integration = RwSignal::new(me.user.integration_alert_emails.unwrap_or(true));
    let insights = RwSignal::new(me.user.insights_emails.unwrap_or(true));
    let insights_enabled = me
        .account
        .as_ref()
        .and_then(|account| account.features.as_ref())
        .and_then(|features| features.insights_digest)
        .unwrap_or(false);
    let integration_disabled = move || !alert.get();
    view! {
        <Section title="Problems with your projects" id="alerts">
            <Row
                label="Alert emails"
                help=view! {
                    <span class="hint">"For projects where you are an admin: store notifications failing, a webhook or an integration that keeps failing, or store credentials that Apple or Google rejected. At most one email a day per problem, and one when it is fixed."</span>
                }
                .into_any()
            >
                <Switch
                    checked=Signal::derive(move || alert.get())
                    label="Email me about problems with my projects".to_string()
                    on_click=Callback::new(move |value| set_flag("alert_emails", value, alert))
                />
            </Row>
            <Row
                label="Integration failures"
                help=view! {
                    <span class="hint">{move || if alert.get() {
                        "When an integration (Amplitude, Segment, Slack …) failed its last 10 deliveries, or more than half of its delivery attempts in the last hour, with a link to its delivery log.".to_string()
                    } else {
                        "Turn on alert emails above to get these.".to_string()
                    }}</span>
                }
                .into_any()
            >
                <Switch
                    checked=Signal::derive(move || integration.get())
                    label="Email me when an integration keeps failing".to_string()
                    disabled=integration_disabled()
                    on_click=Callback::new(move |value| set_flag("integration_alert_emails", value, integration))
                />
            </Row>
            {insights_enabled.then(|| view! {
                <Row
                    label="Weekly growth insights"
                    help=view! {
                        <span class="hint">"Every Monday, for projects where you are an admin: 3 to 5 things to act on, written by FullRevenue AI from your own charts, with the numbers behind them."</span>
                    }
                    .into_any()
                >
                    <Switch
                        checked=Signal::derive(move || insights.get())
                        label="Email me the weekly growth insights digest".to_string()
                        on_click=Callback::new(move |value| set_flag("insights_emails", value, insights))
                    />
                </Row>
            })}
        </Section>
    }
}

#[component]
fn Product() -> impl IntoView {
    let session = expect_context::<Session>();
    let product = RwSignal::new(
        session
            .me
            .get_untracked()
            .and_then(|me| me.user.product_emails)
            .unwrap_or(true),
    );
    view! {
        <Section title="Setup help and tips" id="product">
            <Row
                label="Setup help, tips and product news"
                help=view! {
                    <span class="hint">"Short emails from FullRevenue while you set up: one step and a short video or screenshot each, and they stop once a step is done. Security, billing and alert emails are separate."</span>
                }
                .into_any()
            >
                <Switch
                    checked=Signal::derive(move || product.get())
                    label="Email me setup help, tips and product news".to_string()
                    on_click=Callback::new(move |value| set_flag("product_emails", value, product))
                />
            </Row>
        </Section>
    }
}

#[component]
fn Performance(week: &'static str) -> impl IntoView {
    let settings = RwSignal::new(None::<NotificationSettings>);
    let error = RwSignal::new(None::<String>);
    Effect::new(move |_| {
        spawn_local(async move {
            match api::get::<NotificationSettings>("/auth/notifications").await {
                Ok(answer) => settings.set(Some(answer)),
                Err(failure) => error.set(Some(error_text(&failure))),
            }
        });
    });
    view! {
        <Section
            title="Performance emails"
            id="performance"
            sub_view=view! {
                <p class="acct-sub">
                    "Per project. The weekly summary arrives each "{week}
                    " (your first day of the week, in Date and region) with MRR, revenue, new customers, trials and churn against the week before. Revenue anomaly alerts compare yesterday with the 28 days before it, every morning (UTC)."
                </p>
            }
            .into_any()
        >
            {move || {
                error
                    .get()
                    .map(|message| view! { <div class="acct-pad"><div class="banner err" role="alert">{message}</div></div> }.into_any())
                    .or_else(|| {
                        settings
                            .get()
                            .map(|data| {
                                if data.projects.is_empty() {
                                    view! { <div class="acct-empty">"You are not in any project yet."</div> }.into_any()
                                } else {
                                    view! {
                                        <div class="tbl">
                                            <table class="nmx">
                                                <thead>
                                                    <tr>
                                                        <th>"Project"</th>
                                                        <th>"Weekly summary"</th>
                                                        <th>"Experiment results"</th>
                                                        <th>"Revenue anomalies "<Tag tone="info">"Beta"</Tag></th>
                                                    </tr>
                                                </thead>
                                                <tbody>
                                                    {data.projects.into_iter().map(|project| view! { <ProjectRow project=project settings=settings /> }).collect_view()}
                                                </tbody>
                                            </table>
                                        </div>
                                    }.into_any()
                                }
                            })
                    })
                    .unwrap_or_else(|| view! { <div class="acct-empty">"Loading…"</div> }.into_any())
            }}
            <p class="acct-sub" style="padding-bottom: 14px">
                "Experiment results: one email when both variants have 100 customers, and one when the experiment is stopped. Password resets, invites and security notices always arrive."
            </p>
        </Section>
    }
}

fn update_project(
    settings: RwSignal<Option<NotificationSettings>>,
    project_id: &str,
    update: impl Fn(&mut ProjectNotification),
) {
    settings.update(|data| {
        if let Some(data) = data {
            if let Some(project) = data
                .projects
                .iter_mut()
                .find(|project| project.project.id == project_id)
            {
                update(project);
            }
        }
    });
}

fn put_project(
    settings: RwSignal<Option<NotificationSettings>>,
    project_id: String,
    patch: serde_json::Value,
) {
    spawn_local(async move {
        let path = format!("/auth/notifications/{project_id}");
        if api::put::<serde_json::Value, _>(&path, &patch)
            .await
            .is_err()
        {
            if let Ok(answer) = api::get::<NotificationSettings>("/auth/notifications").await {
                settings.set(Some(answer));
            }
        }
    });
}

#[component]
fn ProjectRow(
    project: ProjectNotification,
    settings: RwSignal<Option<NotificationSettings>>,
) -> impl IntoView {
    let id = project.project.id.clone();
    let name = project.project.name.clone();
    let weekly = project.weekly_summary;
    let experiments = project.experiment_results;
    let anomalies = project.anomaly_alerts;
    let sensitivity = project.anomaly_sensitivity.clone();
    let weekly_for_toggle = id.clone();
    let experiments_for_toggle = id.clone();
    let anomalies_for_toggle = id.clone();
    let sensitivity_for_change = id.clone();
    let id_weekly = id.clone();
    let id_experiments = id.clone();
    let id_anomalies = id.clone();
    let name_for_weekly = name.clone();
    let name_for_experiments = name.clone();
    let name_for_anomalies = name.clone();
    let name_for_sensitivity = name.clone();
    view! {
        <tr data-project=id.clone()>
            <td class="p"><b>{name.clone()}</b></td>
            <td data-label="Weekly summary">
                <Switch
                    checked=Signal::derive(move || {
                        settings
                            .get()
                            .and_then(|data| data.projects.iter().find(|project| project.project.id == weekly_for_toggle).map(|project| project.weekly_summary))
                            .unwrap_or(weekly)
                    })
                    label=format!("Weekly summary for {name_for_weekly}")
                    hide_label=true
                    on_click=Callback::new(move |value| {
                        let id = id_weekly.clone();
                        update_project(settings, &id, |project| project.weekly_summary = value);
                        put_project(settings, id, serde_json::json!({ "weekly_summary": value }));
                    })
                />
            </td>
            <td data-label="Experiment results">
                <Switch
                    checked=Signal::derive(move || {
                        settings
                            .get()
                            .and_then(|data| data.projects.iter().find(|project| project.project.id == experiments_for_toggle).map(|project| project.experiment_results))
                            .unwrap_or(experiments)
                    })
                    label=format!("Experiment results for {name_for_experiments}")
                    hide_label=true
                    on_click=Callback::new(move |value| {
                        let id = id_experiments.clone();
                        update_project(settings, &id, |project| project.experiment_results = value);
                        put_project(settings, id, serde_json::json!({ "experiment_results": value }));
                    })
                />
            </td>
            <td data-label="Revenue anomalies (beta)">
                <div class="nmx-cell">
                    <Switch
                        checked=Signal::derive(move || {
                            settings
                                .get()
                                .and_then(|data| data.projects.iter().find(|project| project.project.id == anomalies_for_toggle).map(|project| project.anomaly_alerts))
                                .unwrap_or(anomalies)
                        })
                        label=format!("Revenue anomalies for {name_for_anomalies}")
                        hide_label=true
                        on_click=Callback::new(move |value| {
                            let id = id_anomalies.clone();
                            update_project(settings, &id, |project| project.anomaly_alerts = value);
                            put_project(settings, id, serde_json::json!({ "anomaly_alerts": value }));
                        })
                    />
                    {move || {
                        let sensitivity = sensitivity.clone();
                        let sensitivity_for_change = sensitivity_for_change.clone();
                        let sensitivity_for_value = sensitivity_for_change.clone();
                        let name_for_sensitivity = name_for_sensitivity.clone();
                        settings
                            .get()
                            .and_then(|data| data.projects.iter().find(|project| project.project.id == sensitivity_for_change).map(|project| project.anomaly_alerts))
                            .unwrap_or(anomalies)
                            .then(|| {
                                let sensitivity = sensitivity.clone();
                                view! {
                                    <select
                                        class="select sens"
                                        aria-label=format!("Sensitivity for {name_for_sensitivity}")
                                        prop:value=move || {
                                            settings
                                                .get()
                                                .and_then(|data| data.projects.iter().find(|project| project.project.id == sensitivity_for_value).map(|project| project.anomaly_sensitivity.clone()))
                                                .unwrap_or_else(|| sensitivity.clone())
                                        }
                                        on:change=move |event| {
                                            let value = event_target_value(&event);
                                            let id = sensitivity_for_change.clone();
                                            update_project(settings, &id, |project| project.anomaly_sensitivity = value.clone());
                                            put_project(settings, id, serde_json::json!({ "anomaly_sensitivity": value }));
                                        }
                                    >
                                        <option value="low">"Low: big moves only"</option>
                                        <option value="medium">"Medium"</option>
                                        <option value="high">"High: smaller moves too"</option>
                                    </select>
                                }
                            })
                    }}
                </div>
            </td>
        </tr>
    }
}
