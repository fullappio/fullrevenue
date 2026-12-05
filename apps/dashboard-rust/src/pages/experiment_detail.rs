//! One experiment, ported from `apps/dashboard/src/pages/experiments/ExperimentDetail.tsx`.

use leptos::prelude::*;
use leptos_router::hooks::{use_navigate, use_params_map};
use leptos_router::NavigateOptions;
use wasm_bindgen_futures::spawn_local;

use crate::api;
use crate::components::icons::Icon;
use crate::components::ui::{Menu, MenuItem, Tag};
use crate::fmt;
use crate::pages::catalog::{Offering, Page};
use crate::pages::customers::describe_rules;
use crate::pages::experiment_lib::{
    format_metric, metric, pct0, signed_pct, status_label, status_tone, type_name, Audience,
    Experiment, MetricValue, Results, VariantResult,
};
use crate::pages::markdown::Markdown;
use crate::pages::settings_ui::ConfirmDialog;
use crate::pages::setup_ui::{Disclosure, KeyValue};
use crate::pages::shell::Shell;
use crate::session::Session;

#[component]
pub fn ExperimentDetailPage() -> impl IntoView {
    let params = use_params_map();
    let project = move || params.read().get("id").unwrap_or_default();
    let experiment_id = move || params.read().get("experiment_id").unwrap_or_default();
    view! { <ExperimentDetail project_id=Signal::derive(project) experiment_id=Signal::derive(experiment_id) /> }
}

#[component]
fn ExperimentDetail(project_id: Signal<String>, experiment_id: Signal<String>) -> impl IntoView {
    let session = expect_context::<Session>();
    let experiment = RwSignal::new(None::<Experiment>);
    let offerings = RwSignal::new(Vec::<Offering>::new());
    let audiences = RwSignal::new(Vec::<Audience>::new());
    let error = RwSignal::new(None::<String>);
    let reload = RwSignal::new(0_u32);
    Effect::new(move |_| {
        let _ = reload.get();
        let project = project_id.get();
        let id = experiment_id.get();
        if project.is_empty() || id.is_empty() {
            return;
        }
        let project_for_experiment = project.clone();
        spawn_local(async move {
            match api::get::<Experiment>(&format!(
                "/v2/projects/{project_for_experiment}/experiments/{id}"
            ))
            .await
            {
                Ok(answer) => experiment.set(Some(answer)),
                Err(failure) => error.set(Some(failure.message)),
            }
        });
        let project_for_offerings = project.clone();
        spawn_local(async move {
            if let Ok(page) = api::get::<Page<Offering>>(&format!("/v2/projects/{project_for_offerings}/offerings?limit=100&expand=items.package.product")).await {
                offerings.set(page.items);
            }
        });
        spawn_local(async move {
            if let Ok(page) =
                api::get::<Page<Audience>>(&format!("/v2/projects/{project}/audiences")).await
            {
                audiences.set(page.items);
            }
        });
    });
    let can_edit = move || {
        let project = project_id.get();
        session
            .me
            .get()
            .and_then(|me| {
                me.projects
                    .iter()
                    .find(|p| p.id == project)
                    .map(|p| p.role != "viewer")
            })
            .unwrap_or(false)
    };
    let project_for_shell = project_id.get_untracked();
    view! {
        <Shell
            title="Experiment"
            project_id=project_for_shell
            crumbs=view! {
                <>
                    <a class="cat-crumb-up" href=move || format!("/projects/{}/experiments", project_id.get())>"Experiments"</a>
                    <span class="cat-crumb-up">"/"</span>
                    <b class="cat-crumb">{move || experiment.get().map(|experiment| experiment.name).unwrap_or_default()}</b>
                </>
            }.into_any()
        >
            <div class="page">
                {move || error.get().map(|message| view! { <div class="banner err" role="alert">{message}</div> })}
                {move || experiment.get().map(|experiment| view! {
                    <LoadedDetail
                        project=project_id.get_untracked()
                        experiment=experiment
                        offerings=offerings.get()
                        audiences=audiences.get()
                        can_edit=can_edit()
                        reload=reload
                    />
                })}
            </div>
        </Shell>
    }
}

#[component]
fn LoadedDetail(
    project: String,
    experiment: Experiment,
    offerings: Vec<Offering>,
    audiences: Vec<Audience>,
    can_edit: bool,
    reload: RwSignal<u32>,
) -> impl IntoView {
    let navigate = use_navigate();
    let acting = RwSignal::new(false);
    let confirm = RwSignal::new(None::<&'static str>);
    let e = experiment;
    let project_for_act = project.clone();
    let project_for_delete = project.clone();
    let act_id = e.id.clone();
    let act = Callback::new(move |action: &'static str| {
        if acting.get_untracked() {
            return;
        }
        acting.set(true);
        let project = project_for_act.clone();
        let id = act_id.clone();
        spawn_local(async move {
            let _ = api::post::<serde_json::Value, _>(
                &format!("/v2/projects/{project}/experiments/{id}/actions/{action}"),
                &serde_json::json!({}),
            )
            .await;
            acting.set(false);
            reload.update(|value| *value += 1);
        });
    });
    let duplicate_name = e.name.clone();
    let duplicate_kind = e.kind.clone();
    let duplicate_primary = e.primary_metric.clone();
    let duplicate_secondary = e.secondary_metrics.clone();
    let duplicate_notes = e.notes.clone();
    let duplicate_enrollment = e.enrollment.clone();
    let duplicate_track = e.track_paywall_views;
    let duplicate_audience_id = e.audience_id.clone();
    let duplicate_audience_rules = e.audience_rules.clone();
    let duplicate_percent = e.enrollment_percent;
    let duplicate_variants = e.variants.clone();
    let duplicate_project = project.clone();
    let duplicate_navigate = navigate.clone();
    let duplicate = Callback::new(move |_| {
        let project = duplicate_project.clone();
        let navigate = duplicate_navigate.clone();
        let body = serde_json::json!({
            "name": format!("{} (copy)", duplicate_name).chars().take(256).collect::<String>(),
            "type": duplicate_kind, "primary_metric": duplicate_primary, "secondary_metrics": duplicate_secondary,
            "notes": duplicate_notes, "enrollment": duplicate_enrollment, "track_paywall_views": duplicate_track,
            "audience_id": duplicate_audience_id, "audience_rules": duplicate_audience_rules, "enrollment_percent": duplicate_percent,
            "variants": duplicate_variants.iter().map(|variant| serde_json::json!({"name": variant.name, "offering_id": variant.offering_id, "placements": variant.placements})).collect::<Vec<_>>(),
        });
        spawn_local(async move {
            if let Ok(copy) =
                api::post::<Experiment, _>(&format!("/v2/projects/{project}/experiments"), &body)
                    .await
            {
                navigate(
                    &format!("/projects/{project}/experiments/{}/edit", copy.id),
                    NavigateOptions::default(),
                );
            }
        });
    });
    let off_name = {
        let offerings = offerings.clone();
        move |id: &str| {
            offerings
                .iter()
                .find(|offering| offering.id == id)
                .map(|offering| offering.lookup_key.clone())
                .unwrap_or_else(|| format!("{id} (deleted)"))
        }
    };
    let status = status_label(&e.status);
    let tone = status_tone(&e.status);
    let kind = type_name(&e.kind);
    let priority = if e.priority.fract() == 0.0 {
        fmt::int(e.priority)
    } else {
        e.priority.to_string()
    };
    let enrolled = fmt::int(e.enrolled_customers.unwrap_or(0.0));
    let audience = e
        .audience_rules
        .as_ref()
        .map(describe_rules)
        .or_else(|| {
            e.audience_id.as_ref().and_then(|id| {
                audiences
                    .iter()
                    .find(|audience| &audience.id == id)
                    .map(|audience| audience.name.clone())
            })
        })
        .unwrap_or_else(|| "Everyone".to_string());
    let setup_rows = vec![
        ("Primary metric".to_string(), view! { {metric(&e.primary_metric).name} }.into_any()),
        ("Secondary metrics".to_string(), view! {
            {if e.secondary_metrics.is_empty() { "None".to_string() } else { e.secondary_metrics.iter().map(|id| metric(id).name).collect::<Vec<_>>().join(", ") }}
        }.into_any()),
        ("Who can join".to_string(), view! {
            {format!("{}, {}% of the audience", if e.enrollment == "new" { "New customers" } else { "New and existing customers" }, e.enrollment_percent)}
        }.into_any()),
        ("Audience".to_string(), view! { {audience.clone()} }.into_any()),
        ("Paywall views".to_string(), view! { {if e.track_paywall_views { "Tracked" } else { "Not tracked" }} }.into_any()),
        ("Dates".to_string(), view! {
            {if let Some(started) = e.started_at {
                format!("Started {}{}{}", fmt::date_time(started), e.paused_at.map(|at| format!(", paused {}", fmt::date_time(at))).unwrap_or_default(), e.stopped_at.map(|at| format!(", stopped {}", fmt::date_time(at))).unwrap_or_default())
            } else {
                format!("Created {}, not started", fmt::date_time(e.created_at))
            }}
        }.into_any()),
    ];
    let experiment_id = e.id.clone();
    let project_for_menu = project.clone();
    let actions = can_edit.then(|| view! {
        <div class="xp-row">
            {(e.status == "draft" || e.status == "paused").then(|| view! {
                <button type="button" class="btn btn-dark" disabled=move || acting.get() on:click=move |_| act.run("start")>{if e.status == "draft" { "Start" } else { "Resume" }}</button>
            })}
            {(e.status == "running").then(|| view! {
                <button type="button" class="btn btn-line" disabled=move || acting.get() on:click=move |_| act.run("pause")>"Pause"</button>
            })}
            {(e.status == "running" || e.status == "paused").then(|| view! {
                <button type="button" class="btn btn-line" disabled=move || acting.get() on:click=move |_| confirm.set(Some("stop"))>"Stop"</button>
            })}
            <Menu
                label="More actions".to_string()
                items={
                    let project = project_for_menu.clone();
                    let id = experiment_id.clone();
                    let edit_project = project.clone();
                    let edit_id = id.clone();
                    vec![
                        MenuItem::action("Edit", "edit", Callback::new(move |_| {
                            let _ = web_sys::window().and_then(|window| window.location().set_href(&format!("/projects/{edit_project}/experiments/{edit_id}/edit")).ok());
                        })),
                        MenuItem::action("Duplicate as a draft", "duplicate", duplicate),
                        MenuItem::separator(),
                        MenuItem { danger: true, disabled: e.status == "running", hint: (e.status == "running").then_some("Stop it first"), ..MenuItem::action("Delete", "trash", Callback::new(move |_| confirm.set(Some("delete")))) },
                    ]
                }
            />
        </div>
    }.into_any());
    let notes = e.notes.clone();
    let variants = e.variants.clone();
    let status_for_draft = e.status.clone();
    let e_id = e.id.clone();
    view! {
        <div class="head">
            <div>
                <h1>{e.name.clone()}</h1>
                <p><Tag tone=tone>{status}</Tag>" "<span class="subtle">{kind}" · priority "{priority}" · "{enrolled}" customers enrolled"</span></p>
            </div>
            {actions}
        </div>
        <div class="two xp-top">
            <section class="panel">
                <div class="ph"><b>"Setup"</b></div>
                <div class="pb"><KeyValue rows=setup_rows /></div>
            </section>
            <section class="panel">
                <div class="ph"><b>"Variants"</b></div>
                <ul class="xp-vlist">
                    {variants.iter().enumerate().map(|(index, variant)| view! {
                        <li>
                            <i class="key" style=format!("background: var(--series-{})", index + 1)></i>
                            <b>{variant.id.to_uppercase()}" · "{variant.name.clone()}</b>
                            <code>{off_name(&variant.offering_id)}</code>
                            {variant.placements.iter().map(|(key, offering)| view! {
                                <small><code>{key.clone()}</code>" → "{offering.as_ref().map(|id| off_name(id)).unwrap_or_else(|| "no paywall".to_string())}</small>
                            }).collect_view()}
                        </li>
                    }).collect_view()}
                </ul>
            </section>
        </div>
        {(!notes.trim().is_empty()).then(|| view! {
            <section class="panel"><div class="ph"><b>"Notes"</b></div><div class="pb"><Markdown text=notes.clone() /></div></section>
        })}
        {if status_for_draft == "draft" {
            view! {
                <div class="banner" role="status">
                    <Icon name="experiments" />
                    <span>"Results appear once the experiment starts and customers join. "<a class="ul" href=format!("/projects/{project}/experiments/{e_id}/edit")>"Review the setup"</a>" or start it."</span>
                </div>
            }.into_any()
        } else {
            view! { <ResultsPanel project=project.clone() experiment=e.clone() /> }.into_any()
        }}
        <ConfirmHost
            kind=Signal::derive(move || confirm.get())
            on_stop=Callback::new(move |_| { act.run("stop"); confirm.set(None); })
            on_delete=Callback::new(move |_| {
                let project = project_for_delete.clone();
                let id = experiment_id.clone();
                let navigate = navigate.clone();
                spawn_local(async move {
                    let _ = api::delete::<serde_json::Value>(&format!("/v2/projects/{project}/experiments/{id}")).await;
                    navigate(&format!("/projects/{project}/experiments"), NavigateOptions::default());
                });
                confirm.set(None);
            })
            on_close=Callback::new(move |_| confirm.set(None))
        />
    }
}

#[component]
fn ResultsPanel(project: String, experiment: Experiment) -> impl IntoView {
    let environment = RwSignal::new("production".to_string());
    let results = RwSignal::new(None::<Results>);
    let error = RwSignal::new(None::<String>);
    let experiment_for_results = experiment.clone();
    Effect::new(move |_| {
        let project = project.clone();
        let id = experiment_for_results.id.clone();
        let env = environment.get();
        spawn_local(async move {
            match api::get::<Results>(&format!(
                "/v2/projects/{project}/experiments/{id}/results?environment={env}"
            ))
            .await
            {
                Ok(answer) => results.set(Some(answer)),
                Err(failure) => error.set(Some(failure.message)),
            }
        });
    });
    view! {
        <section class="panel" aria-labelledby="xp-results">
            <div class="ph"><b id="xp-results">"Results"</b></div>
            <div class="xp-filters">
                <label><span class="label">"Environment"</span>
                    <select aria-label="Environment" class="select" prop:value=move || environment.get() on:change=move |event| environment.set(event_target_value(&event))>
                        <option value="production">"Production"</option>
                        <option value="sandbox">"Sandbox"</option>
                    </select>
                </label>
            </div>
            {move || error.get().map(|message| view! { <div class="pb"><div class="banner err" role="alert">{message}</div></div> })}
            {move || results.get().map(|results| view! { <ResultsLoaded results=results experiment=experiment.clone() /> })}
            {move || results.get().is_none().then(|| view! { <div class="pb subtle">"Loading results…"</div> })}
        </section>
    }
}

#[component]
fn ResultsLoaded(results: Results, experiment: Experiment) -> impl IntoView {
    let variants = results.variants.items.clone();
    let control = results.control_variant_id.clone();
    let primary = results.primary_metric.clone();
    let guidance = results.guidance.clone();
    let tone = if guidance
        .leader
        .as_ref()
        .map(|leader| guidance.enough_data && leader.chance_to_beat_control >= 0.95)
        .unwrap_or(false)
    {
        "ok"
    } else if guidance.enough_data {
        ""
    } else {
        "warn"
    };
    let mut shown = vec![primary.clone()];
    for id in &results.secondary_metrics {
        if !shown.contains(id) {
            shown.push(id.clone());
        }
    }
    let rest = crate::pages::experiment_lib::EXPERIMENT_METRICS
        .iter()
        .map(|metric| metric.id.to_string())
        .filter(|id| !shown.contains(id))
        .collect::<Vec<_>>();
    let shown_for_table = shown.clone();
    let rest_for_table = rest.clone();
    let variants_for_all = variants.clone();
    let primary_for_all = primary.clone();
    let control_for_all = control.clone();
    let variants_for_kpis = variants.clone();
    view! {
        <>
            <div class="pb xp-stack">
                <div class=format!("banner {tone}") role="status" data-testid="xp-guidance">
                    <Icon name=if tone == "ok" { "check" } else { "hourglass" } />
                    <span>{guidance.message}</span>
                </div>
                <div class="kpis xp-kpis" style=format!("grid-template-columns: repeat({}, minmax(0, 1fr))", variants.len())>
                    {variants_for_kpis.iter().enumerate().map(|(index, variant)| view! {
                        <div class="kpi">
                            <div class="lab"><span><i class="key" style=format!("background: var(--series-{})", index + 1)></i>" "{variant.id.to_uppercase()}" · "{variant.name.clone()}</span></div>
                            <div class="v">{crate::fmt::int(variant.customers)}</div>
                            <div class="meta">
                                "customers"
                                {experiment.track_paywall_views.then(|| format!(" · {} viewed a paywall", crate::fmt::int(variant.paywall_viewers)))}
                                " · "<code>{variant.offering_id.clone().unwrap_or_else(|| "—".to_string())}</code>
                            </div>
                        </div>
                    }).collect_view()}
                </div>
            </div>
            <MetricTable ids=shown_for_table variants=variants.clone() primary=primary.clone() control=control.clone() />
            <div class="pb">
                <Disclosure title="All metrics".to_string() sub=format!("{} more: counts, totals and the other rates", rest.len())>
                    <MetricTable ids=rest_for_table variants=variants_for_all primary=primary_for_all control=control_for_all />
                </Disclosure>
            </div>
        </>
    }
}

fn metric_cell(
    value: Option<&MetricValue>,
    metric_id: &str,
    variant_id: &str,
    control: &str,
) -> AnyView {
    let metric = metric(metric_id);
    let Some(value) = value else {
        return "—".into_any();
    };
    let good = |number: Option<f64>| {
        number
            .map(|number| {
                if metric.better == "higher" {
                    if number > 0.0 {
                        "up"
                    } else if number == 0.0 {
                        ""
                    } else {
                        "down"
                    }
                } else if number < 0.0 {
                    "up"
                } else if number == 0.0 {
                    ""
                } else {
                    "down"
                }
            })
            .unwrap_or("")
    };
    view! {
        <span class="xp-val">{format_metric(metric_id, value.value)}</span>
        {value.lower.map(|lower| view! {
            <small class="mono">"95%: "{format_metric(metric_id, Some(lower))}" to "{format_metric(metric_id, value.upper)}</small>
        })}
        {(metric.kind == "rate").then(|| value.denominator.map(|denominator| view! {
            <small class="mono">{crate::fmt::int(value.numerator.unwrap_or(0.0))}" of "{crate::fmt::int(denominator)}</small>
        }))}
        {(!variant_id.is_empty() && variant_id != control).then(|| value.lift.map(|lift| view! {
            <small class=format!("mono {}", good(Some(lift)))>
                "Lift "{signed_pct(Some(lift))}
                {value.lift_lower.map(|lower| format!(" ({} to {})", signed_pct(Some(lower)), signed_pct(value.lift_upper)))}
            </small>
        }))}
        {(!variant_id.is_empty() && variant_id != control).then(|| value.chance_to_beat_control.map(|chance| view! {
            <small class="mono"><b>{pct0(Some(chance))}</b>" chance to beat the control"</small>
        }))}
    }
    .into_any()
}

#[component]
fn MetricTable(
    ids: Vec<String>,
    variants: Vec<VariantResult>,
    primary: String,
    control: String,
) -> impl IntoView {
    view! {
        <div class="tbl xp-mt">
            <table>
                <thead><tr><th>"Metric"</th>{variants.iter().map(|variant| view! { <th>{variant.id.to_uppercase()}" · "{variant.name.clone()}</th> }).collect_view()}</tr></thead>
                <tbody>
                    {ids.into_iter().map(|id| {
                        let metric = metric(&id);
                        view! {
                            <tr data-metric=id.clone()>
                                <th scope="row"><b>{metric.name}</b>{if id == primary { Some(view! { " "<Tag tone="gold">"Primary"</Tag> }) } else { None }}<small>{metric.description}</small></th>
                                {variants.iter().map(|variant| view! { <td>{metric_cell(variant.metrics.get(&id), &id, &variant.id, &control)}</td> }).collect_view()}
                            </tr>
                        }
                    }).collect_view()}
                </tbody>
            </table>
        </div>
    }
}

#[component]
fn ConfirmHost(
    kind: Signal<Option<&'static str>>,
    on_stop: Callback<()>,
    on_delete: Callback<()>,
    on_close: Callback<()>,
) -> impl IntoView {
    view! {
        {move || kind.get().map(|kind| view! {
            <ConfirmDialog
                title=if kind == "stop" { "Stop this experiment?" } else { "Delete this experiment?" }.to_string()
                confirm_label=if kind == "stop" { "Stop experiment" } else { "Delete" }.to_string()
                danger=true
                on_confirm=Callback::new(move |_| if kind == "stop" { on_stop.run(()) } else { on_delete.run(()) })
                on_close=on_close
            >
                <p>{if kind == "stop" {
                    "On their next request, its customers get what targeting gives them, or join another running experiment that accepts them. Results keep updating, but a stopped experiment cannot run again."
                } else {
                    "Its enrollments and results are deleted. On their next request, its customers get what targeting gives them, or join another running experiment."
                }}</p>
            </ConfirmDialog>
        })}
    }
}
