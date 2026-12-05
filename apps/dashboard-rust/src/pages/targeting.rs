//! Targeting, ported from `apps/dashboard/src/pages/targeting/Targeting.tsx`: the live/scheduled/
//! inactive rules, the default offering, audiences and the rule dialog. Audience conditions are a
//! later block.

use std::collections::HashMap;

use leptos::prelude::*;
use leptos_router::hooks::use_params_map;
use wasm_bindgen_futures::spawn_local;

use crate::components::icons::Icon;
use crate::components::ui::{Dialog, EmptyState, Menu, MenuItem, PageHead, Tag};
use crate::pages::catalog::{list_all, Offering};
use crate::pages::shell::Shell;
use crate::session::Session;

#[derive(Clone, Debug, Default, serde::Deserialize)]
struct Rule {
    #[serde(default)]
    id: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    audience_id: Option<String>,
    #[serde(default)]
    offering_id: String,
    #[serde(default)]
    placements: HashMap<String, Option<String>>,
    #[serde(default)]
    position: f64,
    #[serde(default)]
    state: String,
    #[serde(default)]
    starts_at: Option<f64>,
    #[serde(default)]
    ends_at: Option<f64>,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
struct Audience {
    #[serde(default)]
    id: String,
    #[serde(default)]
    name: String,
}

fn phase_of(rule: &Rule, now: f64) -> &'static str {
    if rule.state != "active" || rule.ends_at.map(|at| at <= now).unwrap_or(false) {
        return "inactive";
    }
    if rule.starts_at.map(|at| at > now).unwrap_or(false) {
        return "scheduled";
    }
    "live"
}

#[component]
pub fn TargetingPage() -> impl IntoView {
    let params = use_params_map();
    view! {
        {move || {
            let id = params.read().get("id").unwrap_or_default();
            view! { <Targeting project_id=id /> }
        }}
    }
}

#[component]
fn Targeting(project_id: String) -> impl IntoView {
    let tab = RwSignal::new("live".to_string());
    let rules = RwSignal::new(None::<Vec<Rule>>);
    let audiences = RwSignal::new(Vec::<Audience>::new());
    let offerings = RwSignal::new(Vec::<Offering>::new());
    let loading = RwSignal::new(true);
    let error = RwSignal::new(None::<String>);
    let dialog = RwSignal::new(None::<RuleDialogState>);
    let deleting = RwSignal::new(None::<Rule>);
    let reload = RwSignal::new(0_u32);
    let session = expect_context::<Session>();
    let project_for_edit = project_id.clone();
    let can_edit = move || {
        session
            .me
            .get()
            .and_then(|me| {
                me.projects
                    .iter()
                    .find(|project| project.id == project_for_edit)
                    .map(|project| project.role != "viewer")
            })
            .unwrap_or(false)
    };
    let editable_signal = RwSignal::new(false);
    Effect::new(move |_| editable_signal.set(can_edit()));

    let project_for_load = project_id.clone();
    Effect::new(move |_| {
        let _ = reload.get();
        let project = project_for_load.clone();
        loading.set(true);
        error.set(None);
        let project_rules = project.clone();
        spawn_local(async move {
            if let Ok(mut page) = crate::api::get::<crate::pages::catalog::Page<Rule>>(&format!(
                "/v2/projects/{project_rules}/targeting_rules"
            ))
            .await
            {
                page.items.sort_by(|a, b| {
                    a.position
                        .partial_cmp(&b.position)
                        .unwrap_or(std::cmp::Ordering::Equal)
                });
                rules.set(Some(page.items));
            } else {
                error.set(Some("The rules could not be loaded.".to_string()));
            }
        });
        let project_aud = project.clone();
        spawn_local(async move {
            if let Ok(page) = crate::api::get::<crate::pages::catalog::Page<Audience>>(&format!(
                "/v2/projects/{project_aud}/audiences"
            ))
            .await
            {
                audiences.set(page.items);
            }
        });
        let project_off = project.clone();
        spawn_local(async move {
            match list_all::<Offering>(&format!("/v2/projects/{project_off}/offerings")).await {
                Ok(items) => {
                    offerings.set(items);
                    loading.set(false);
                }
                Err(failure) => {
                    error.set(Some(failure.message));
                    loading.set(false);
                }
            }
        });
    });

    let now = js_sys::Date::now();
    let by_phase = move || {
        let all = rules.get().unwrap_or_default();
        let mut out = HashMap::new();
        for phase in ["live", "scheduled", "inactive"] {
            out.insert(
                phase,
                all.iter()
                    .filter(|rule| phase_of(rule, now) == phase)
                    .cloned()
                    .collect::<Vec<_>>(),
            );
        }
        out
    };
    let project_for_move = project_id.clone();
    let move_rule = Callback::new(move |(id, delta): (String, i64)| {
        let Some(mut all) = rules.get_untracked() else {
            return;
        };
        all.sort_by(|a, b| {
            a.position
                .partial_cmp(&b.position)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        let phase = tab.get_untracked();
        let positions = all
            .iter()
            .enumerate()
            .filter(|(_, rule)| phase_of(rule, js_sys::Date::now()) == phase)
            .map(|(index, _)| index)
            .collect::<Vec<_>>();
        let mut ids = positions
            .iter()
            .map(|index| all[*index].id.clone())
            .collect::<Vec<_>>();
        let Some(from) = ids.iter().position(|value| value == &id) else {
            return;
        };
        let to = from as i64 + delta;
        if to < 0 || to >= ids.len() as i64 {
            return;
        }
        let moved = ids.remove(from);
        ids.insert(to as usize, moved);
        for (position, value) in positions.into_iter().zip(ids) {
            all[position].id = value;
        }
        let project = project_for_move.clone();
        let rule_ids = all.into_iter().map(|rule| rule.id).collect::<Vec<_>>();
        spawn_local(async move {
            let _ = crate::api::post::<serde_json::Value, _>(
                &format!("/v2/projects/{project}/targeting_rules/actions/reorder"),
                &serde_json::json!({ "rule_ids": rule_ids }),
            )
            .await;
            reload.update(|value| *value += 1);
        });
    });

    let project_for_shell = project_id.clone();
    let project_for_rows = project_id.clone();
    let project_for_default = project_id.clone();
    let project_for_dialog = project_id.clone();
    let project_for_delete = project_id.clone();

    view! {
        <Shell title="Targeting" project_id=project_for_shell>
            <div class="page">
                <PageHead
                    title="Targeting"
                    sub="Show different offerings to different customers without an app release. Rules are checked from top to bottom; the first live rule that matches decides."
                    actions=view! {
                        {move || editable_signal.get().then(|| if tab.get() == "audiences" {
                            view! { <button type="button" class="btn btn-dark"><Icon name="plus" />"New audience"</button> }.into_any()
                        } else {
                            view! {
                                <Menu
                                    label="New rule".to_string()
                                    text="New rule".to_string()
                                    variant="dark"
                                    items=vec![
                                        MenuItem { disabled: offerings.get().is_empty(), hint: offerings.get().is_empty().then_some("Create an offering first"), ..MenuItem::action("Create from scratch", "plus", Callback::new(move |_| dialog.set(Some(RuleDialogState { existing: None })))) },
                                        MenuItem { disabled: true, hint: Some("FullRevenue AI is not available here."), ..MenuItem::action("Create with FullRevenue AI", "spark", Callback::new(|_| ())) },
                                    ]
                                />
                            }.into_any()
                        })}
                    }.into_any()
                />
                <div class="tabs">
                    <div role="tablist" aria-label="Targeting">
                        {move || {
                            let phases = by_phase();
                            let tabs = vec![
                                ("live".to_string(), format!("Live · {}", phases.get("live").map(Vec::len).unwrap_or(0))),
                                ("scheduled".to_string(), format!("Scheduled · {}", phases.get("scheduled").map(Vec::len).unwrap_or(0))),
                                ("inactive".to_string(), format!("Inactive · {}", phases.get("inactive").map(Vec::len).unwrap_or(0))),
                                ("audiences".to_string(), "Audiences".to_string()),
                            ];
                            tabs.into_iter().map(|(value, label)| {
                                let aria_value = value.clone();
                                let tabindex_value = value.clone();
                                let id = format!("targeting-{value}");
                                let controls = format!("targeting-{value}-panel");
                                let click_value = value.clone();
                                view! {
                                    <button id=id type="button" role="tab" aria-selected=move || (tab.get() == aria_value.clone()).to_string() aria-controls=controls tabindex=move || if tab.get() == tabindex_value.clone() { "0" } else { "-1" } on:click=move |_| tab.set(click_value.clone())>{label}</button>
                                }
                            }).collect_view()
                        }}
                    </div>
                </div>
                {move || error.get().map(|message| view! { <div class="banner err" role="alert">{message}</div> })}
                {move || loading.get().then(|| view! { <div class="panel pb subtle">"Loading…"</div> })}
                {move || {
                    if loading.get() || error.get().is_some() {
                        return ().into_any();
                    }
                    let project_for_rows = project_for_rows.clone();
                    let project_for_default = project_for_default.clone();
                    let editable = editable_signal.get();
                    let phase = tab.get();
                    if phase == "audiences" {
                        return view! {
                            {if audiences.get().is_empty() {
                                view! { <EmptyState title="No audiences" text="An audience is a set of conditions on customers, such as country, app version, subscription status or a custom attribute." /> }.into_any()
                            } else {
                                view! { <div class="panel tbl"><table><thead><tr><th>"Audience"</th><th>"Conditions"</th></tr></thead><tbody>{audiences.get().into_iter().map(|audience| view! { <tr><td>{audience.name}</td><td class="subtle">"Conditions"</td></tr> }).collect_view()}</tbody></table></div> }.into_any()
                            }}
                        }.into_any();
                    }
                    let shown = by_phase().get(phase.as_str()).cloned().unwrap_or_default();
                    let empty_text = match phase.as_str() {
                        "live" => "No live rules: everyone sees the default offering below. Add a rule to show another offering to an audience, or per placement.",
                        "scheduled" => "No scheduled rules. A rule that is on with a start date ahead waits here until it starts.",
                        _ => "No inactive rules. Rules you turn off, and rules past their end date, wait here.",
                    };
                    view! {
                        <div class="tg-stack" role="tabpanel" id=format!("targeting-{phase}-panel") aria-labelledby=format!("targeting-{phase}")>
                            {if shown.is_empty() {
                                view! { <EmptyState title=format!("No {phase} rules") text=if offerings.get().is_empty() { "Create an offering first.".to_string() } else { empty_text.to_string() } /> }.into_any()
                            } else {
                                view! {
                                    <ol class="tg-list">
                                        {shown.iter().enumerate().map(|(index, rule)| {
                                            let rule = rule.clone();
                                            let audience = rule.audience_id.as_ref().and_then(|id| audiences.get().into_iter().find(|audience| &audience.id == id).map(|audience| audience.name)).unwrap_or_else(|| "Any audience".to_string());
                                            let offering = offerings.get().into_iter().find(|offering| offering.id == rule.offering_id).map(|offering| offering.lookup_key).unwrap_or_else(|| rule.offering_id.clone());
                                            let placements = rule.placements.clone();
                                            let tone = if phase == "live" { "up" } else if phase == "scheduled" { "info" } else { "muted" };
                                            let status = if phase == "live" { "Live" } else if phase == "scheduled" { "Scheduled" } else if rule.state == "active" { "Ended" } else { "Off" };
                                            let menu_rule = rule.clone();
                                            let menu_rule_edit = rule.clone();
                                            let menu_rule_state = rule.clone();
                                            let menu_rule_delete = rule.clone();
                                            let project_menu = project_for_rows.clone();
                                            let project_copy = project_menu.clone();
                                            let up_id = rule.id.clone();
                                            let down_id = rule.id.clone();
                                            let items = vec![
                                                MenuItem::action("Edit", "edit", Callback::new(move |_| dialog.set(Some(RuleDialogState { existing: Some(menu_rule_edit.clone()) })))),
                                                MenuItem::action(if menu_rule_state.state == "active" { "Turn off" } else { "Turn on" }, if menu_rule_state.state == "active" { "archive" } else { "refresh" }, Callback::new(move |_| {
                                                    let rule = menu_rule_state.clone();
                                                    let project = project_menu.clone();
                                                    spawn_local(async move {
                                                        let _ = crate::api::post::<serde_json::Value, _>(&format!("/v2/projects/{project}/targeting_rules/{}", crate::fmt::encode_uri_component(&rule.id)), &serde_json::json!({ "state": if rule.state == "active" { "inactive" } else { "active" } })).await;
                                                        reload.update(|value| *value += 1);
                                                    });
                                                })),
                                                MenuItem { disabled: index == 0, ..MenuItem::action("Move up", "up", Callback::new(move |_| move_rule.run((up_id.clone(), -1)))) },
                                                MenuItem { disabled: index + 1 == shown.len(), ..MenuItem::action("Move down", "down", Callback::new(move |_| move_rule.run((down_id.clone(), 1)))) },
                                                MenuItem::action("Duplicate", "duplicate", Callback::new(move |_| {
                                                    let rule = menu_rule.clone();
                                                    let project = project_copy.clone();
                                                    spawn_local(async move {
                                                        let _ = crate::api::post::<serde_json::Value, _>(&format!("/v2/projects/{project}/targeting_rules"), &serde_json::json!({ "name": format!("{} (copy)", rule.name), "audience_id": rule.audience_id, "offering_id": rule.offering_id, "placements": rule.placements, "state": "inactive", "starts_at": rule.starts_at, "ends_at": rule.ends_at })).await;
                                                        reload.update(|value| *value += 1);
                                                    });
                                                })),
                                                MenuItem::separator(),
                                                MenuItem { danger: true, ..MenuItem::action("Delete", "trash", Callback::new(move |_| deleting.set(Some(menu_rule_delete.clone())))) },
                                            ];
                                            view! {
                                                <li class="tg-card" aria-label=format!("Rule {}", rule.name)>
                                                    <div class="tg-card-h">
                                                        {editable.then(|| view! { <button type="button" class="ib grip" draggable="true" aria-label=format!("Move {}. Use the up and down arrow keys.", rule.name) title="Drag to reorder"><Icon name="grip" /></button> })}
                                                        <span class="pos mono">{index + 1}</span>
                                                        <b class="tg-name">{rule.name.clone()}</b>
                                                        <Tag tone=tone>{status}</Tag>
                                                        {editable.then(|| view! { <Menu label=format!("Actions for {}", rule.name) items=items /> })}
                                                    </div>
                                                    <div class="tg-card-b">
                                                        <p>"If customer matches "<b>{audience}</b>" then show"</p>
                                                        <ul>
                                                            {placements.iter().map(|(placement, offering)| view! { <li>{if let Some(offering) = offering { view! { <code>{offerings.get().into_iter().find(|item| &item.id == offering).map(|item| item.lookup_key).unwrap_or_else(|| offering.clone())}</code> }.into_any() } else { view! { <b>"no paywall"</b> }.into_any() } }" for "<code>{placement.clone()}</code></li> }).collect_view()}
                                                            <li><code>{offering}</code>" for "{if placements.is_empty() { "every placement" } else { "all other cases" }}</li>
                                                        </ul>
                                                    </div>
                                                </li>
                                            }
                                        }).collect_view()}
                                    </ol>
                                }.into_any()
                            }}
                            {if phase == "live" && !offerings.get().is_empty() {
                                let current = offerings.get().into_iter().find(|offering| offering.is_current);
                                view! {
                                    <section class="panel tg-default" aria-labelledby="tg-default">
                                        <div class="ph"><b id="tg-default">"Default offering"</b></div>
                                        <div class="pb">
                                            <div class="field">
                                                <label for="tg-default-off">"Select default offering"</label>
                                                <select id="tg-default-off" class="select" prop:value=current.as_ref().map(|offering| offering.id.clone()).unwrap_or_default() disabled=!editable on:change=move |event| {
                                                    let value = event_target_value(&event);
                                                    let project = project_for_default.clone();
                                                    spawn_local(async move {
                                                        let _ = crate::api::post::<serde_json::Value, _>(&format!("/v2/projects/{project}/offerings/{}", crate::fmt::encode_uri_component(&value)), &serde_json::json!({ "is_current": true })).await;
                                                        reload.update(|value| *value += 1);
                                                    });
                                                }>
                                                    {current.is_none().then(|| view! { <option value="" disabled>"Choose an offering"</option> })}
                                                    {offerings.get().into_iter().filter(|offering| offering.state != "inactive" || offering.is_current).map(|offering| view! { <option value=offering.id.clone()>{format!("{} ({})", offering.display_name, offering.lookup_key)}</option> }).collect_view()}
                                                </select>
                                                <span class="hint">"Show the selected offering to customers who don't match any of the rules above."</span>
                                            </div>
                                        </div>
                                    </section>
                                }.into_any()
                            } else { ().into_any() }}
                        </div>
                    }.into_any()
                }}
            </div>
            {move || dialog.get().map(|state| view! {
                <RuleDialog project_id=project_for_dialog.clone() existing=state.existing audiences=audiences.get() offerings=offerings.get() on_saved=Callback::new(move |_| { dialog.set(None); reload.update(|value| *value += 1); }) on_close=Callback::new(move |_| dialog.set(None)) />
            })}
            {move || deleting.get().map(|rule| {
                let id = rule.id.clone();
                let project = project_for_delete.clone();
                view! {
                    <crate::pages::settings_ui::ConfirmDialog title="Delete this rule?".to_string() confirm_label="Delete rule".to_string() danger=true on_confirm=Callback::new(move |_| {
                        let project = project.clone();
                        let id = id.clone();
                        spawn_local(async move {
                            let _ = crate::api::delete::<serde_json::Value>(&format!("/v2/projects/{project}/targeting_rules/{}", crate::fmt::encode_uri_component(&id))).await;
                            reload.update(|value| *value += 1);
                        });
                        deleting.set(None);
                    }) on_close=Callback::new(move |_| deleting.set(None))>
                        <p>"Customers it matched get the next matching rule, or the default offering."</p>
                    </crate::pages::settings_ui::ConfirmDialog>
                }
            })}
        </Shell>
    }
}

fn to_local(ms: f64) -> String {
    let date = js_sys::Date::new(&wasm_bindgen::JsValue::from_f64(ms));
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}",
        date.get_full_year(),
        date.get_month() + 1,
        date.get_date(),
        date.get_hours(),
        date.get_minutes()
    )
}

#[derive(Clone)]
struct RuleDialogState {
    existing: Option<Rule>,
}

#[component]
fn RuleDialog(
    project_id: String,
    existing: Option<Rule>,
    audiences: Vec<Audience>,
    offerings: Vec<Offering>,
    on_saved: Callback<()>,
    on_close: Callback<()>,
) -> impl IntoView {
    let is_edit = existing.is_some();
    let name = RwSignal::new(
        existing
            .as_ref()
            .map(|rule| rule.name.clone())
            .unwrap_or_default(),
    );
    let audience = RwSignal::new(
        existing
            .as_ref()
            .and_then(|rule| rule.audience_id.clone())
            .unwrap_or_default(),
    );
    let servable = offerings
        .iter()
        .filter(|offering| offering.state != "inactive")
        .cloned()
        .collect::<Vec<_>>();
    let default_offering = existing
        .as_ref()
        .map(|rule| rule.offering_id.clone())
        .or_else(|| {
            servable
                .iter()
                .find(|offering| !offering.is_current)
                .map(|offering| offering.id.clone())
        })
        .or_else(|| servable.first().map(|offering| offering.id.clone()))
        .unwrap_or_default();
    let offering = RwSignal::new(default_offering);
    let placements = RwSignal::new(
        existing
            .as_ref()
            .map(|rule| {
                rule.placements
                    .iter()
                    .map(|(key, value)| (key.clone(), value.clone().unwrap_or_default()))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default(),
    );
    let starts = RwSignal::new(
        existing
            .as_ref()
            .and_then(|rule| rule.starts_at)
            .map(to_local)
            .unwrap_or_default(),
    );
    let ends = RwSignal::new(
        existing
            .as_ref()
            .and_then(|rule| rule.ends_at)
            .map(to_local)
            .unwrap_or_default(),
    );
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let project_for_save = project_id.clone();
    let save = Callback::new(move |_| {
        let name_value = name.get_untracked().trim().to_string();
        if name_value.is_empty() {
            error.set(Some("Name the rule.".to_string()));
            return;
        }
        let rows = placements.get_untracked();
        if rows.iter().any(|(key, _)| {
            !key.chars()
                .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '-'))
        }) {
            error.set(Some(
                "Placement identifiers are letters, digits, dots, dashes or underscores."
                    .to_string(),
            ));
            return;
        }
        if rows
            .iter()
            .map(|(key, _)| key)
            .collect::<std::collections::HashSet<_>>()
            .len()
            != rows.len()
        {
            error.set(Some("Each placement can be listed once.".to_string()));
            return;
        }
        busy.set(true);
        error.set(None);
        let project = project_for_save.clone();
        let existing_id = existing.as_ref().map(|rule| rule.id.clone());
        let datetime = |value: &str| -> Option<f64> {
            if value.is_empty() {
                return None;
            }
            let date = js_sys::Date::new(&value.to_string().into());
            let ms = date.get_time();
            ms.is_finite().then_some(ms)
        };
        let body = serde_json::json!({
            "name": name_value,
            "audience_id": (!audience.get_untracked().is_empty()).then_some(audience.get_untracked()),
            "offering_id": offering.get_untracked(),
            "placements": rows.into_iter().map(|(key, value)| (key, (!value.is_empty()).then_some(value))).collect::<HashMap<_, _>>(),
            "starts_at": datetime(&starts.get_untracked()),
            "ends_at": datetime(&ends.get_untracked()),
        });
        let on_saved = on_saved;
        let on_close = on_close;
        spawn_local(async move {
            let result = if let Some(id) = existing_id {
                crate::api::post::<serde_json::Value, _>(
                    &format!(
                        "/v2/projects/{project}/targeting_rules/{}",
                        crate::fmt::encode_uri_component(&id)
                    ),
                    &body,
                )
                .await
            } else {
                crate::api::post::<serde_json::Value, _>(
                    &format!("/v2/projects/{project}/targeting_rules"),
                    &body,
                )
                .await
            };
            match result {
                Ok(_) => {
                    on_saved.run(());
                    on_close.run(());
                }
                Err(failure) => {
                    error.set(Some(failure.message));
                    busy.set(false);
                }
            }
        });
    });
    let footer = view! {
        <button type="button" class="btn btn-line" on:click=move |_| on_close.run(())>"Cancel"</button>
        <button type="button" class="btn btn-dark" disabled=move || busy.get() on:click=move |_| save.run(())>{move || if busy.get() { "Saving…" } else { "Save" }}</button>
    }.into_any();
    let choices = offerings
        .iter()
        .filter(|item| item.state != "inactive")
        .cloned()
        .collect::<Vec<_>>();
    view! {
        <Dialog title=if is_edit { "Edit targeting rule" } else { "New targeting rule" } footer=footer on_close=on_close>
            <form style="display: flex; flex-direction: column; gap: 12px" on:submit=move |event| { event.prevent_default(); save.run(()); } novalidate=true>
                <div class="field"><label for="rule-name">"Name"</label><input id="rule-name" class="input" placeholder="Summer sale for Germany" prop:value=move || name.get() on:input=move |event| name.set(event_target_value(&event)) /></div>
                <div class="field"><label for="rule-aud">"Audience"</label><select id="rule-aud" class="select" prop:value=move || audience.get() on:change=move |event| audience.set(event_target_value(&event))><option value="">"Any audience"</option>{audiences.iter().map(|audience| view! { <option value=audience.id.clone()>{audience.name.clone()}</option> }).collect_view()}</select><span class="hint">"Who this rule applies to."</span></div>
                <div class="field"><label for="rule-off">"Current offering"</label><select id="rule-off" class="select" prop:value=move || offering.get() on:change=move |event| offering.set(event_target_value(&event))>{choices.iter().map(|item| view! { <option value=item.id.clone()>{format!("{} ({})", item.display_name, item.lookup_key)}</option> }).collect_view()}</select><span class="hint">"What Offerings.current returns for them, and what every placement not listed below shows."</span></div>
                <div>
                    <div class="label">"Placements"</div>
                    <p class="subtle" style="margin: 2px 0 6px">"Optional. A placement is a spot in your app, such as onboarding_end, asked for with getCurrentOffering(forPlacement:)."</p>
                    {move || placements.get().iter().enumerate().map(|(index, (key, value))| {
                        let key = key.clone();
                        let value = value.clone();
                        view! {
                            <div style="display: flex; gap: 6px; margin-bottom: 6px">
                                <input aria-label=format!("Placement {}", index + 1) class="input mono" placeholder="onboarding_end" prop:value=key.clone() on:input=move |event| {
                                    let input = event_target_value(&event);
                                    placements.update(|rows| if let Some(row) = rows.get_mut(index) { row.0 = input; });
                                } />
                                <select aria-label=format!("Placement offering {}", index + 1) class="select" prop:value=value.clone() on:change=move |event| {
                                    let input = event_target_value(&event);
                                    placements.update(|rows| if let Some(row) = rows.get_mut(index) { row.1 = input; });
                                }><option value="">"No paywall"</option>{choices.iter().map(|item| view! { <option value=item.id.clone()>{item.lookup_key.clone()}</option> }).collect_view()}</select>
                                <button type="button" class="btn btn-ghost" aria-label=format!("Remove placement {}", index + 1) on:click=move |_| placements.update(|rows| { rows.remove(index); })><Icon name="trash" /></button>
                            </div>
                        }
                    }).collect_view()}
                    <button type="button" class="btn btn-ghost" on:click=move |_| { let fallback = offering.get_untracked(); placements.update(|rows| rows.push((String::new(), fallback))); }><Icon name="plus" />"Add a placement"</button>
                </div>
                <div class="xp-grid2">
                    <div class="field"><label for="rule-start">"Starts"</label><input id="rule-start" type="datetime-local" class="input" prop:value=move || starts.get() on:input=move |event| starts.set(event_target_value(&event)) /><span class="hint">"Optional. Empty: as soon as it is on."</span></div>
                    <div class="field"><label for="rule-end">"Ends"</label><input id="rule-end" type="datetime-local" class="input" prop:value=move || ends.get() on:input=move |event| ends.set(event_target_value(&event)) /><span class="hint">"Optional. Empty: until you turn it off."</span></div>
                </div>
                {move || error.get().map(|message| view! { <div class="banner err" role="alert">{message}</div> })}
            </form>
        </Dialog>
    }
}
