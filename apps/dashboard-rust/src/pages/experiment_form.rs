//! The experiment create/edit form, ported from
//! `apps/dashboard/src/pages/experiments/ExperimentForm.tsx`.

use std::collections::{HashMap, HashSet};

use leptos::prelude::*;
use leptos_router::hooks::{use_navigate, use_params_map, use_query_map};
use leptos_router::NavigateOptions;
use wasm_bindgen_futures::spawn_local;

use crate::api;
use crate::components::icons::Icon;
use crate::components::ui::{Field, Menu, MenuItem};
use crate::pages::catalog::{Offering, Page};
use crate::pages::customers::{
    blank_condition, describe_rules, from_rules, incomplete, to_rules, ConditionBuilder,
};
use crate::pages::experiment_lib::{
    is_primary_metric, metric, treatment_help, type_defaults, type_name, variant_default_name,
    Audience, Experiment, TargetingRule, EXPERIMENT_METRICS, EXPERIMENT_TYPES, MAX_VARIANTS,
    VARIANT_IDS,
};
use crate::pages::lifecycle_ui::Tabs;
use crate::pages::markdown::Markdown;
use crate::pages::setup_ui::Check;
use crate::pages::shell::Shell;
use crate::session::Session;

#[derive(Clone, Debug, Default, PartialEq)]
struct VariantDraft {
    name: String,
    offering: String,
    placements: HashMap<String, String>,
}

#[component]
pub fn ExperimentFormPage() -> impl IntoView {
    let params = use_params_map();
    let query = use_query_map();
    let project_id = move || params.read().get("id").unwrap_or_default();
    let experiment_id = move || params.read().get("experiment_id").unwrap_or_default();
    let start_type = move || query.read().get("type").unwrap_or_default();
    view! {
        <ExperimentForm
            project_id=Signal::derive(project_id)
            experiment_id=Signal::derive(experiment_id)
            start_type=Signal::derive(start_type)
        />
    }
}

#[component]
fn ExperimentForm(
    project_id: Signal<String>,
    experiment_id: Signal<String>,
    start_type: Signal<String>,
) -> impl IntoView {
    let session = expect_context::<Session>();
    let navigate = use_navigate();
    let experiment = RwSignal::new(None::<Experiment>);
    let offerings = RwSignal::new(Vec::<Offering>::new());
    let audiences = RwSignal::new(Vec::<Audience>::new());
    let rules = RwSignal::new(Vec::<TargetingRule>::new());
    let suggestions = RwSignal::new(HashMap::<String, Vec<String>>::new());
    let error = RwSignal::new(None::<String>);
    let initialized = RwSignal::new(false);

    let name = RwSignal::new(String::new());
    let kind = RwSignal::new("other".to_string());
    let primary = RwSignal::new("initial_conversion_rate".to_string());
    let secondary = RwSignal::new(Vec::<String>::new());
    let notes = RwSignal::new(String::new());
    let notes_tab = RwSignal::new("write".to_string());
    let variants = RwSignal::new(vec![
        VariantDraft {
            name: "Control".to_string(),
            offering: String::new(),
            placements: HashMap::new(),
        },
        VariantDraft {
            name: "Treatment B".to_string(),
            offering: String::new(),
            placements: HashMap::new(),
        },
    ]);
    let placement_keys = RwSignal::new(Vec::<String>::new());
    let new_placement = RwSignal::new(None::<String>);
    let enrollment = RwSignal::new("new".to_string());
    let track = RwSignal::new(false);
    let audience_mode = RwSignal::new("everyone".to_string());
    let audience_id = RwSignal::new(String::new());
    let groups = RwSignal::new(vec![vec![blank_condition()]]);
    let pct = RwSignal::new("100".to_string());
    let errors = RwSignal::new(HashMap::<String, String>::new());
    let banner = RwSignal::new(None::<String>);
    let busy = RwSignal::new(None::<&'static str>);
    let estimate = RwSignal::new(None::<(f64, f64, bool)>);

    let project_for_load = project_id;
    Effect::new(move |_| {
        let project = project_for_load.get();
        let id = experiment_id.get();
        if project.is_empty() {
            return;
        }
        let project_value = project.clone();
        spawn_local(async move {
            if let Ok(page) = api::get::<Page<Offering>>(&format!(
                "/v2/projects/{project_value}/offerings?limit=100&expand=items.package.product"
            ))
            .await
            {
                offerings.set(page.items);
            }
        });
        let project_value = project.clone();
        spawn_local(async move {
            if let Ok(page) =
                api::get::<Page<Audience>>(&format!("/v2/projects/{project_value}/audiences")).await
            {
                audiences.set(page.items);
            }
        });
        let project_value = project.clone();
        spawn_local(async move {
            if let Ok(page) = api::get::<Page<TargetingRule>>(&format!(
                "/v2/projects/{project_value}/targeting_rules"
            ))
            .await
            {
                rules.set(page.items);
            }
        });
        let project_value = project.clone();
        spawn_local(async move {
            if let Ok(answer) = api::get::<serde_json::Value>(&format!(
                "/v2/projects/{project_value}/audiences/filter_options?fields=mediaSource,campaign,adGroup,keyword,ad,creative"
            ))
            .await
            {
                let mut map = HashMap::new();
                if let Some(items) = answer.get("items").and_then(|value| value.as_array()) {
                    for item in items {
                        let Some(field) = item.get("field").and_then(|value| value.as_str()) else { continue };
                        let values = item.get("options").and_then(|value| value.as_array()).map(|options| options.iter().filter_map(|option| option.get("id").and_then(|value| value.as_str()).map(str::to_string)).collect()).unwrap_or_default();
                        map.insert(field.to_string(), values);
                    }
                }
                suggestions.set(map);
            }
        });
        if !id.is_empty() {
            let project_value = project.clone();
            spawn_local(async move {
                match api::get::<Experiment>(&format!(
                    "/v2/projects/{project_value}/experiments/{id}"
                ))
                .await
                {
                    Ok(answer) => experiment.set(Some(answer)),
                    Err(failure) => error.set(Some(failure.message)),
                }
            });
        }
    });

    // Fill the form once the experiment and the catalog have answered.
    Effect::new(move |_| {
        if initialized.get_untracked() {
            return;
        }
        let existing = experiment.get();
        let editing = !experiment_id.get().is_empty();
        if editing && existing.is_none() {
            return;
        }
        let offerings_value = offerings.get();
        if offerings_value.is_empty() {
            return;
        }
        let chosen_type = existing
            .as_ref()
            .map(|e| e.kind.clone())
            .unwrap_or_else(|| {
                let start = start_type.get();
                if EXPERIMENT_TYPES.iter().any(|kind| kind.id == start) {
                    start
                } else {
                    "other".to_string()
                }
            });
        let defaults = type_defaults(&chosen_type);
        let existing_variants = existing
            .as_ref()
            .map(|e| e.variants.clone())
            .unwrap_or_default();
        let current = offerings_value
            .iter()
            .find(|o| o.is_current)
            .or_else(|| offerings_value.first());
        name.set(
            existing
                .as_ref()
                .map(|e| e.name.clone())
                .unwrap_or_else(|| {
                    if chosen_type != "other" {
                        format!("{} test", type_name(&chosen_type))
                    } else {
                        String::new()
                    }
                }),
        );
        kind.set(chosen_type.clone());
        primary.set(
            existing
                .as_ref()
                .map(|e| e.primary_metric.clone())
                .unwrap_or_else(|| defaults.0.to_string()),
        );
        secondary.set(
            existing
                .as_ref()
                .map(|e| e.secondary_metrics.clone())
                .unwrap_or_else(|| defaults.1.iter().map(|id| id.to_string()).collect()),
        );
        notes.set(
            existing
                .as_ref()
                .map(|e| e.notes.clone())
                .unwrap_or_default(),
        );
        let drafts = if existing_variants.is_empty() {
            vec![
                VariantDraft {
                    name: variant_default_name("a"),
                    offering: current.map(|o| o.id.clone()).unwrap_or_default(),
                    placements: HashMap::new(),
                },
                VariantDraft {
                    name: variant_default_name("b"),
                    offering: String::new(),
                    placements: HashMap::new(),
                },
            ]
        } else {
            existing_variants
                .iter()
                .map(|variant| VariantDraft {
                    name: variant.name.clone(),
                    offering: variant.offering_id.clone(),
                    placements: variant
                        .placements
                        .iter()
                        .map(|(key, value)| (key.clone(), value.clone().unwrap_or_default()))
                        .collect(),
                })
                .collect()
        };
        let keys = existing_variants
            .iter()
            .flat_map(|variant| variant.placements.keys().cloned())
            .collect::<HashSet<_>>()
            .into_iter()
            .collect::<Vec<_>>();
        variants.set(drafts);
        placement_keys.set(keys);
        enrollment.set(
            existing
                .as_ref()
                .map(|e| e.enrollment.clone())
                .unwrap_or_else(|| "new".to_string()),
        );
        track.set(
            existing
                .as_ref()
                .map(|e| e.track_paywall_views)
                .unwrap_or(false),
        );
        audience_mode.set(
            existing
                .as_ref()
                .map(|e| {
                    if e.audience_rules.is_some() {
                        "custom"
                    } else if e.audience_id.is_some() {
                        "saved"
                    } else {
                        "everyone"
                    }
                })
                .unwrap_or("everyone")
                .to_string(),
        );
        audience_id.set(
            existing
                .as_ref()
                .and_then(|e| e.audience_id.clone())
                .or_else(|| audiences.get().first().map(|a| a.id.clone()))
                .unwrap_or_default(),
        );
        groups.set(
            existing
                .as_ref()
                .and_then(|e| e.audience_rules.as_ref())
                .map(from_rules)
                .unwrap_or_else(|| vec![vec![blank_condition()]]),
        );
        pct.set(
            existing
                .as_ref()
                .map(|e| e.enrollment_percent)
                .unwrap_or(100.0)
                .to_string(),
        );
        initialized.set(true);
    });

    // Estimate (POST /experiments/actions/estimate) when the enrollment inputs are complete.
    Effect::new(move |_| {
        if !initialized.get() {
            return;
        }
        let mode = audience_mode.get();
        let current_groups = groups.get();
        let estimable =
            mode != "custom" || (!current_groups.is_empty() && !incomplete(&current_groups));
        if !estimable {
            estimate.set(None);
            return;
        }
        let body = serde_json::json!({
            "audience_id": if mode == "saved" { Some(audience_id.get()) } else { None },
            "audience_rules": if mode == "custom" { Some(to_rules(&current_groups)) } else { None },
            "enrollment": enrollment.get(),
            "enrollment_percent": pct.get().parse::<f64>().unwrap_or(100.0),
            "variant_count": variants.get().len(),
        });
        let project = project_id.get();
        spawn_local(async move {
            if let Ok(answer) = api::post::<serde_json::Value, _>(
                &format!("/v2/projects/{project}/experiments/actions/estimate"),
                &body,
            )
            .await
            {
                let matching = answer
                    .get("matching_customers")
                    .and_then(|value| value.as_f64())
                    .unwrap_or(0.0);
                let per = answer
                    .get("customers_per_variant")
                    .and_then(|value| value.as_f64())
                    .unwrap_or(0.0);
                let approximate = answer
                    .get("is_approximate")
                    .and_then(|value| value.as_bool())
                    .unwrap_or(false);
                estimate.set(Some((matching, per, approximate)));
            }
        });
    });

    let locked = move || {
        experiment
            .get()
            .map(|e| e.status != "draft")
            .unwrap_or(false)
    };
    let read_only = move || {
        let project = project_id.get();
        !session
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
    let project_for_crumbs = project_id;
    let project_for_save = project_id;
    let navigate_for_save = navigate.clone();
    let save = Callback::new(move |mode: &'static str| {
        let mut map = HashMap::new();
        if name.get_untracked().trim().is_empty() {
            map.insert("name".to_string(), "Name the experiment.".to_string());
        }
        let locked = locked();
        let current_variants = variants.get_untracked();
        if !locked {
            for (index, variant) in current_variants.iter().enumerate() {
                if variant.offering.is_empty() {
                    map.insert(
                        format!("v{index}"),
                        if index == 0 {
                            "Pick the offering customers see today."
                        } else {
                            "Pick an offering, or create one from the control."
                        }
                        .to_string(),
                    );
                }
                if variant.name.trim().is_empty() {
                    map.insert(format!("vn{index}"), "Name the variant.".to_string());
                }
            }
            if audience_mode.get_untracked() == "saved" && audience_id.get_untracked().is_empty() {
                map.insert(
                    "audience".to_string(),
                    "There is no saved audience yet: choose Everyone or custom filters."
                        .to_string(),
                );
            }
            if audience_mode.get_untracked() == "custom"
                && (groups.get_untracked().is_empty() || incomplete(&groups.get_untracked()))
            {
                map.insert(
                    "audience".to_string(),
                    "Fill in every condition's value, or remove the condition.".to_string(),
                );
            }
        }
        let number = pct.get_untracked().parse::<f64>().unwrap_or(0.0);
        if number.fract() != 0.0 || !(1.0..=100.0).contains(&number) {
            map.insert(
                "pct".to_string(),
                "A whole percentage from 1 to 100.".to_string(),
            );
        }
        errors.set(map.clone());
        banner.set(None);
        if !map.is_empty() {
            banner.set(Some("Fix the highlighted fields.".to_string()));
            return;
        }
        busy.set(Some(mode));
        let project = project_for_save.get_untracked();
        let id = experiment_id.get_untracked();
        let editing = !id.is_empty();
        let live = serde_json::json!({
            "name": name.get_untracked().trim(),
            "type": kind.get_untracked(),
            "primary_metric": primary.get_untracked(),
            "secondary_metrics": secondary.get_untracked().into_iter().filter(|id| id != &primary.get_untracked()).collect::<Vec<_>>(),
            "notes": notes.get_untracked(),
            "enrollment_percent": number,
        });
        let body = if locked {
            live
        } else {
            let mut object = live.as_object().cloned().unwrap_or_default();
            object.insert(
                "enrollment".to_string(),
                serde_json::json!(enrollment.get_untracked()),
            );
            object.insert(
                "track_paywall_views".to_string(),
                serde_json::json!(if enrollment.get_untracked() == "new_and_existing" {
                    true
                } else {
                    track.get_untracked()
                }),
            );
            object.insert(
                "audience_id".to_string(),
                if audience_mode.get_untracked() == "saved" {
                    serde_json::json!(audience_id.get_untracked())
                } else {
                    serde_json::Value::Null
                },
            );
            object.insert(
                "audience_rules".to_string(),
                if audience_mode.get_untracked() == "custom" {
                    serde_json::json!(to_rules(&groups.get_untracked()))
                } else {
                    serde_json::Value::Null
                },
            );
            object.insert("variants".to_string(), serde_json::json!(current_variants.iter().map(|variant| serde_json::json!({
                "name": variant.name.trim(),
                "offering_id": variant.offering,
                "placements": variant.placements.iter().map(|(key, value)| (key.clone(), if value.is_empty() { serde_json::Value::Null } else { serde_json::json!(value) })).collect::<HashMap<_, _>>(),
            })).collect::<Vec<_>>()));
            serde_json::Value::Object(object)
        };
        let url = if editing {
            format!("/v2/projects/{project}/experiments/{id}")
        } else {
            format!("/v2/projects/{project}/experiments")
        };
        let navigate = navigate_for_save.clone();
        spawn_local(async move {
            match api::post::<Experiment, _>(&url, &body).await {
                Ok(saved) => {
                    if mode == "start" {
                        let _ = api::post::<serde_json::Value, _>(
                            &format!(
                                "/v2/projects/{project}/experiments/{}/actions/start",
                                saved.id
                            ),
                            &serde_json::json!({}),
                        )
                        .await;
                    }
                    navigate(
                        &format!("/projects/{project}/experiments/{}", saved.id),
                        NavigateOptions::default(),
                    );
                }
                Err(failure) => {
                    banner.set(Some(failure.message));
                    busy.set(None);
                }
            }
        });
    });
    let add_variant = Callback::new(move |_: ()| {
        let mut list = variants.get_untracked();
        if list.len() >= MAX_VARIANTS {
            return;
        }
        let id = VARIANT_IDS[list.len()];
        let base = list.first().cloned().unwrap_or_default();
        let placements = placement_keys
            .get_untracked()
            .into_iter()
            .map(|key| {
                (
                    key.clone(),
                    base.placements.get(&key).cloned().unwrap_or_default(),
                )
            })
            .collect();
        list.push(VariantDraft {
            name: variant_default_name(id),
            offering: String::new(),
            placements,
        });
        variants.set(list);
    });
    let project_for_cancel = project_id.get_untracked();
    view! {
        <Shell
            title="Experiment"
            project_id=project_for_shell
            crumbs=view! {
                <>
                    <a class="cat-crumb-up" href=move || format!("/projects/{}/experiments", project_for_crumbs.get())>"Experiments"</a>
                    <span class="cat-crumb-up">"/"</span>
                    <b class="cat-crumb">{move || if experiment_id.get().is_empty() { "New".to_string() } else { experiment.get().map(|e| e.name).unwrap_or_default() }}</b>
                </>
            }.into_any()
        >
            <div class="page xp-form">
                {move || error.get().map(|message| view! { <div class="banner err" role="alert">{message}</div> })}
                {move || (!initialized.get()).then(|| view! { <div class="panel pb subtle">"Loading…"</div> })}
                {move || initialized.get().then(|| view! {
                    <form on:submit=move |event| { event.prevent_default(); save.run("draft"); } novalidate=true>
                        {(read_only()).then(|| view! {
                            <div class="banner" role="status">"Your role in this project can view experiments but not change them."</div>
                        })}
                        <div class="head">
                            <div>
                                <h1>{move || if experiment.get().is_some() { format!("Edit {}", name.get()) } else { "New experiment".to_string() }}</h1>
                                <p>{if locked() {
                                    "This experiment has started: its variants, enrollment and audience are fixed. Name, type, metrics, notes and the share of customers can still change."
                                } else {
                                    "Test offerings against each other. Each customer always sees the same variant, and results compare conversion, revenue and retention."
                                }}</p>
                            </div>
                        </div>
                        <section class="panel xp-sec" aria-labelledby="xp-details">
                            <div class="ph"><b id="xp-details">"Details"</b></div>
                            <div class="pb xp-stack">
                                <div class="xp-grid2">
                                    <div class="field">
                                        <label for="xp-name">"Name"</label>
                                        <input id="xp-name" class="input" maxlength="256" prop:value=move || name.get() aria-invalid=move || errors.get().contains_key("name").to_string() on:input=move |event| name.set(event_target_value(&event)) placeholder="Annual plan first" />
                                        {move || errors.get().get("name").map(|message| view! { <span class="err" role="alert">{message.clone()}</span> })}
                                    </div>
                                    <div class="field">
                                        <label for="xp-type">"Experiment type"</label>
                                        <select id="xp-type" class="select" prop:value=move || kind.get() on:change=move |event| {
                                            let next = event_target_value(&event);
                                            let was = type_defaults(&kind.get_untracked());
                                            if !locked() {
                                                if primary.get_untracked() == was.0 {
                                                    primary.set(type_defaults(&next).0.to_string());
                                                }
                                                if secondary.get_untracked() == was.1.iter().map(|id| id.to_string()).collect::<Vec<_>>() {
                                                    secondary.set(type_defaults(&next).1.iter().map(|id| id.to_string()).collect());
                                                }
                                            }
                                            kind.set(next);
                                        }>
                                            {EXPERIMENT_TYPES.iter().map(|kind| view! { <option value=kind.id>{kind.name}</option> }).collect_view()}
                                        </select>
                                        <span class="hint">{move || EXPERIMENT_TYPES.iter().find(|item| item.id == kind.get()).map(|item| item.hint).unwrap_or("")}</span>
                                    </div>
                                </div>
                                <div class="field">
                                    <label for="xp-primary">"Primary metric"</label>
                                    <select id="xp-primary" class="select" prop:value=move || primary.get() on:change=move |event| primary.set(event_target_value(&event))>
                                        {EXPERIMENT_METRICS.iter().filter(|metric| is_primary_metric(metric.id)).map(|metric| view! { <option value=metric.id>{metric.name}</option> }).collect_view()}
                                    </select>
                                    <span class="hint">{move || format!("{} It decides the winner.", metric(&primary.get()).description)}</span>
                                </div>
                                <fieldset class="xp-fs">
                                    <legend class="label">"Secondary metrics "<span class="subtle">"(up to 12)"</span></legend>
                                    <div class="xp-checks">
                                        {EXPERIMENT_METRICS.iter().filter(|metric| metric.id != primary.get_untracked()).map(|metric| {
                                            let id = metric.id.to_string();
                                            let checked = secondary.get().contains(&id);
                                            let full = secondary.get().iter().filter(|id| *id != &primary.get()).count() >= 12;
                                            let id_for_change = id.clone();
                                            view! {
                                                <Check checked=checked label=metric.name.to_string() disabled=!checked && full on_change=Callback::new(move |next| {
                                                    let mut list = secondary.get_untracked();
                                                    if next { list.push(id_for_change.clone()); } else { list.retain(|item| item != &id_for_change); }
                                                    secondary.set(list);
                                                }) />
                                            }
                                        }).collect_view()}
                                    </div>
                                </fieldset>
                                <div>
                                    <Tabs label="Notes".to_string() id_base="xp-notes".to_string() value=Signal::derive(move || notes_tab.get()) tabs=vec![("write".to_string(),"Notes".to_string()),("preview".to_string(),"Preview".to_string())] on_change=Callback::new(move |value| notes_tab.set(value)) />
                                    {move || if notes_tab.get() == "write" {
                                        view! {
                                            <div role="tabpanel" id="xp-notes-write-panel" aria-labelledby="xp-notes-write">
                                                <textarea id="xp-notes-text" aria-label="Notes" class="textarea xp-notes" maxlength="20000" placeholder="## Hypothesis\nShowing the annual plan first raises realized LTV per customer by 10%, because…\n\n- What we change\n- What we expect" prop:value=move || notes.get() on:input=move |event| notes.set(event_target_value(&event))></textarea>
                                            </div>
                                        }.into_any()
                                    } else {
                                        view! {
                                            <div class="xp-notes-prev" role="tabpanel" id="xp-notes-preview-panel" aria-label="Notes preview">
                                                {if notes.get().trim().is_empty() { view! { <p class="subtle">"Nothing to preview yet."</p> }.into_any() } else { view! { <Markdown text=notes.get() /> }.into_any() }}
                                            </div>
                                        }.into_any()
                                    }}
                                    <span class="subtle xp-hint">"Markdown: headings, lists, **bold**, *italic*, `code` and links."</span>
                                </div>
                            </div>
                        </section>
                        <section class="panel xp-sec" aria-labelledby="xp-variants">
                            <div class="ph">
                                <b id="xp-variants">"Variants"</b>
                                {(!locked()).then(|| view! {
                                    <span class="link xp-tools">
                                        {(!rules.get().is_empty()).then(|| view! {
                                            <Menu label="Import from targeting".to_string() text="Import from targeting".to_string() icon="targeting" items=rules.get().into_iter().map(|rule| {
                                                MenuItem::action(Box::leak(rule.name.into_boxed_str()), "targeting", Callback::new(move |_| {}))
                                            }).collect() />
                                        })}
                                        <button type="button" class="btn btn-line" on:click=move |_| new_placement.set(Some(String::new()))><Icon name="plus" />"Add placement"</button>
                                        <button type="button" class="btn btn-line" disabled={move || variants.get().len() >= MAX_VARIANTS} on:click=move |_| add_variant.run(())><Icon name="plus" />"Add variant"</button>
                                    </span>
                                })}
                            </div>
                            <div class="pb xp-stack">
                                <p class="section-sub">"Customers are split evenly between the variants. Each variant gives the app a current offering and, for each placement, the offering to show there."</p>
                                {move || new_placement.get().map(|_text| view! {
                                    <div class="xp-newpl">
                                        <Field label="Placement identifier" html_for="xp-newpl" hint="The id your app passes to getCurrentOffering(forPlacement:), such as onboarding_end.".to_string()>
                                            <input id="xp-newpl" class="input mono" autofocus prop:value=move || new_placement.get().unwrap_or_default() on:input=move |event| new_placement.set(Some(event_target_value(&event))) />
                                        </Field>
                                        <div class="xp-row">
                                            <button type="button" class="btn btn-dark" disabled=move || new_placement.get().unwrap_or_default().is_empty() on:click=move |_| {
                                                if let Some(key) = new_placement.get_untracked() {
                                                    let mut keys = placement_keys.get_untracked();
                                                    if !keys.contains(&key) { keys.push(key.clone()); placement_keys.set(keys); }
                                                    variants.update(|list| for variant in list { variant.placements.entry(key.clone()).or_default(); });
                                                }
                                                new_placement.set(None);
                                            }>"Add"</button>
                                            <button type="button" class="btn btn-line" on:click=move |_| new_placement.set(None)>"Cancel"</button>
                                        </div>
                                    </div>
                                })}
                                <div class=move || format!("xp-variants n{}", variants.get().len())>
                                    {move || variants.get().into_iter().enumerate().map(|(index, variant)| {
                                        let id = VARIANT_IDS.get(index).copied().unwrap_or("a").to_uppercase();
                                        let locked = locked();
                                        let offering = variant.offering.clone();
                                        let placements = variant.placements.clone();
                                        let offerings_now = offerings.get();
                                        view! {
                                            <div class="xp-variant" role="group" aria-label=format!("Variant {id}")>
                                                <div class="xp-variant-h">
                                                    <span class="xp-vid">{id.clone()}</span>
                                                    <input aria-label=format!("Variant {id} name") class="input" maxlength="100" disabled=locked prop:value=move || variants.get().get(index).map(|v| v.name.clone()).unwrap_or_default() on:input=move |event| variants.update(|list| if let Some(v) = list.get_mut(index) { v.name = event_target_value(&event) }) />
                                                    {(index >= 2 && !locked).then(|| view! {
                                                        <button type="button" class="ib" aria-label=format!("Remove variant {id}") on:click=move |_| {
                                                            let mut list = variants.get_untracked();
                                                            list.remove(index);
                                                            variants.set(list);
                                                        }><Icon name="trash" /></button>
                                                    })}
                                                </div>
                                                {errors.get().get(&format!("vn{index}")).map(|message| view! { <span class="err" role="alert">{message.clone()}</span> })}
                                                <div class="field">
                                                    <label for=format!("xp-off-{index}")>{if index == 0 { "Offering (control: what customers see today)" } else { "Offering" }}</label>
                                                    <select id=format!("xp-off-{index}") class="select" disabled=locked prop:value=move || variants.get().get(index).map(|v| v.offering.clone()).unwrap_or_default() on:change=move |event| variants.update(|list| if let Some(v) = list.get_mut(index) { v.offering = event_target_value(&event) })>
                                                        <option value="" disabled>"Choose an offering"</option>
                                                        {offerings_now.iter().filter(|o| o.state != "inactive" || o.id == offering).map(|o| view! {
                                                            <option value=o.id.clone()>{o.display_name.clone()}" ("{o.lookup_key.clone()}")"{if o.is_current { " · current" } else { "" }}{if o.state == "inactive" { " · archived" } else { "" }}</option>
                                                        }).collect_view()}
                                                    </select>
                                                    {errors.get().get(&format!("v{index}")).map(|message| view! { <span class="err" role="alert">{message.clone()}</span> })}
                                                </div>
                                                {(index > 0 && offering.is_empty() && !locked).then(|| view! {
                                                    <div class="xp-create">
                                                        <p>{move || treatment_help(&kind.get()).to_string()}</p>
                                                        <button type="button" class="btn btn-dark"><Icon name="duplicate" />"Create offering"</button>
                                                    </div>
                                                })}
                                                {placement_keys.get().into_iter().map(|key| {
                                                    let key_for_value = key.clone();
                                                    let key_for_change = key.clone();
                                                    let key_for_filter = key.clone();
                                                    let placements_for_value = placements.clone();
                                                    let placements_for_filter = placements.clone();
                                                    view! {
                                                        <div class="xp-pl">
                                                            <label for=format!("xp-pl-{index}-{key}") class="xp-pl-k"><code>{key.clone()}</code></label>
                                                            <select id=format!("xp-pl-{index}-{key}") aria-label=format!("Variant {id} placement {key}") class="select" disabled=locked prop:value=move || placements_for_value.get(&key_for_value).cloned().unwrap_or_default() on:change={
                                                                let key = key_for_change.clone();
                                                                move |event| variants.update(|list| if let Some(v) = list.get_mut(index) { v.placements.insert(key.clone(), event_target_value(&event)); })
                                                            }>
                                                                <option value="">"No paywall"</option>
                                                                {offerings_now.iter().filter(|o| o.state != "inactive" || Some(&o.id) == placements_for_filter.get(&key_for_filter)).map(|o| view! { <option value=o.id.clone()>{o.lookup_key.clone()}</option> }).collect_view()}
                                                            </select>
                                                        </div>
                                                    }
                                                }).collect_view()}
                                            </div>
                                        }
                                    }).collect_view()}
                                </div>
                            </div>
                        </section>
                        <section class="panel xp-sec" aria-labelledby="xp-enroll">
                            <div class="ph"><b id="xp-enroll">"Enrollment"</b></div>
                            <div class="pb xp-stack">
                                <div class="choice" role="group" aria-label="Who can join">
                                    <button type="button" aria-pressed=move || (enrollment.get() == "new").to_string() disabled=locked on:click=move |_| enrollment.set("new".to_string())>
                                        <Icon name="userplus" /><span><b>"New customers"</b><small>"Customers first seen after the experiment starts. Best for paywalls people meet in onboarding."</small></span>
                                    </button>
                                    <button type="button" aria-pressed=move || (enrollment.get() == "new_and_existing").to_string() disabled=locked on:click=move |_| { enrollment.set("new_and_existing".to_string()); track.set(true); }>
                                        <Icon name="customers" /><span><b>"New and existing customers"</b><small>"Anyone who asks for offerings while it runs. Results count customers from their first paywall view."</small></span>
                                    </button>
                                </div>
                                <Check checked=track.get() || enrollment.get() == "new_and_existing" disabled=locked() || enrollment.get() == "new_and_existing" label="Track paywall views for better analysis".to_string() hint=if enrollment.get() == "new_and_existing" { "Required for new and existing customers." } else { "FullRevenue paywalls report views on their own; custom paywalls call trackCustomPaywallImpression. Results can then show only customers who saw a paywall." } on_change=Callback::new(move |value| track.set(value)) />
                            </div>
                        </section>
                        <section class="panel xp-sec" aria-labelledby="xp-aud">
                            <div class="ph"><b id="xp-aud">"Audience"</b></div>
                            <div class="pb xp-stack">
                                <div class="radio-row" role="radiogroup" aria-label="Audience">
                                    {[("everyone", "Everyone"), ("saved", "Saved audience"), ("custom", "Custom filters")].into_iter().map(|(value, label)| {
                                        view! {
                                            <label>
                                                <input type="radio" name="xp-aud" value=value checked=move || audience_mode.get() == value disabled=locked on:change=move |_| audience_mode.set(value.to_string()) />{label}
                                            </label>
                                        }
                                    }).collect_view()}
                                </div>
                                {(audience_mode.get() == "saved").then(|| view! {
                                    <div class="field">
                                        <label for="xp-aud-id">"Saved audience"</label>
                                        <select id="xp-aud-id" class="select" disabled=locked prop:value=move || audience_id.get() on:change=move |event| audience_id.set(event_target_value(&event))>
                                            {audiences.get().into_iter().map(|audience| view! { <option value=audience.id.clone()>{audience.name.clone()}</option> }).collect_view()}
                                        </select>
                                        <span class="hint">{move || audiences.get().into_iter().find(|a| a.id == audience_id.get()).map(|a| describe_rules(&a.rules)).unwrap_or_default()}</span>
                                    </div>
                                })}
                                {(audience_mode.get() == "custom").then(|| view! {
                                    <ConditionBuilder groups=groups suggestions=suggestions />
                                })}
                                <div class="xp-grid2">
                                    <div class="field">
                                        <label for="xp-pct">"Audience percentage"</label>
                                        <input id="xp-pct" class="input" inputmode="numeric" prop:value=move || pct.get() aria-invalid=move || errors.get().contains_key("pct").to_string() on:input=move |event| pct.set(event_target_value(&event).chars().filter(|ch| ch.is_ascii_digit()).take(3).collect()) />
                                        <span class="hint">"The share of matching customers who join. The rest see the usual offering."</span>
                                        {errors.get().get("pct").map(|message| view! { <span class="err" role="alert">{message.clone()}</span> })}
                                    </div>
                                    {(!locked()).then(|| view! {
                                        <div class="xp-est" aria-live="polite">
                                            <div><span class="label">"Matching customers (last 7 days)"</span><b class="mono" data-testid="xp-est-matching">{move || estimate.get().map(|(matching, _, approximate)| format!("{}{}", if approximate { "≈ " } else { "" }, crate::fmt::int(matching))).unwrap_or_else(|| "…".to_string())}</b></div>
                                            <div><span class="label">"Customers per variant (last 7 days)"</span><b class="mono" data-testid="xp-est-per">{move || estimate.get().map(|(_, per, _)| crate::fmt::int(per)).unwrap_or_else(|| "…".to_string())}</b></div>
                                        </div>
                                    })}
                                </div>
                            </div>
                        </section>
                        {move || banner.get().map(|message| view! { <div class="banner err" role="alert">{message}</div> })}
                        <div class="xp-foot">
                            <a class="btn btn-ghost" href=if experiment_id.get().is_empty() { format!("/projects/{project_for_cancel}/experiments") } else { format!("/projects/{}/experiments/{}", project_id.get(), experiment_id.get()) }>"Cancel"</a>
                            <span></span>
                            {(!read_only()).then(|| view! {
                                <button type="submit" class="btn btn-line" disabled=move || busy.get().is_some()>{move || if busy.get() == Some("draft") { "Saving…" } else if locked() { "Save changes" } else { "Save as draft" }}</button>
                                {(!experiment.get().map(|e| e.status != "draft").unwrap_or(false)).then(|| view! {
                                    <button type="button" class="btn btn-dark" disabled=move || busy.get().is_some() on:click=move |_| save.run("start")>{move || if busy.get() == Some("start") { "Starting…" } else { "Start experiment" }}</button>
                                })}
                            })}
                        </div>
                    </form>
                })}
            </div>
        </Shell>
    }
}
