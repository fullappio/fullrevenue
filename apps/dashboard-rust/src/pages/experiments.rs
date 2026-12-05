//! Experiments list, ported from `apps/dashboard/src/pages/experiments/Experiments.tsx`. The
//! experiment form and detail are later blocks and show a placeholder.

use leptos::prelude::*;
use leptos_router::hooks::{use_location, use_params_map};
use wasm_bindgen_futures::spawn_local;

use crate::components::icons::Icon;
use crate::components::ui::{Menu, MenuItem, PageHead, Tag};
use crate::pages::shell::Shell;
use crate::session::Session;

const STARTERS: &[(&str, &str, &str, &str)] = &[
    ("introductory_offer", "dollar", "Introductory offer", "Test an introductory price, such as the first month for $1.99, against the price you charge today."),
    ("free_trial_offer", "hourglass", "Free trial offer", "Test a longer or shorter free trial, or a trial against none."),
    ("paywall_design", "paywalls", "Paywall design", "Keep the products and change the paywall: layout, copy, images or the plan selected first."),
    ("price_point", "dollar", "Price point", "Test a higher or lower price for the same plan."),
    ("subscription_duration", "refresh", "Subscription duration", "Test plan lengths against each other, such as annual against monthly or weekly."),
    ("subscription_ordering", "updown", "Subscription ordering", "Show the same plans in another order, or with another plan first."),
];

use crate::pages::experiment_detail::ExperimentDetailPage;
use crate::pages::experiment_form::ExperimentFormPage;
use crate::pages::experiment_lib::Experiment;

#[component]
pub fn ExperimentsPage() -> impl IntoView {
    let params = use_params_map();
    view! {
        {move || {
            let read = params.read();
            let project = read.get("id").unwrap_or_default();
            let experiment = read.get("experiment_id");
            let pathname = use_location().pathname.get_untracked();
            let is_new = pathname.ends_with("/new");
            let is_edit = pathname.ends_with("/edit");
            drop(read);
            if is_new || is_edit {
                view! { <ExperimentFormPage /> }.into_any()
            } else if experiment.is_some() {
                view! { <ExperimentDetailPage /> }.into_any()
            } else {
                view! { <Experiments project_id=project /> }.into_any()
            }
        }}
    }
}

#[component]
fn Experiments(project_id: String) -> impl IntoView {
    let experiments = RwSignal::new(None::<Vec<Experiment>>);
    let error = RwSignal::new(None::<String>);
    let session = expect_context::<Session>();
    let project_for_shell = project_id.clone();
    let project_for_load = project_id.clone();
    Effect::new(move |_| {
        let project = project_for_load.clone();
        spawn_local(async move {
            match crate::api::get::<crate::pages::catalog::Page<Experiment>>(&format!(
                "/v2/projects/{project}/experiments"
            ))
            .await
            {
                Ok(mut page) => {
                    page.items.sort_by(|a, b| {
                        a.priority
                            .partial_cmp(&b.priority)
                            .unwrap_or(std::cmp::Ordering::Equal)
                            .then(
                                a.created_at
                                    .partial_cmp(&b.created_at)
                                    .unwrap_or(std::cmp::Ordering::Equal),
                            )
                    });
                    experiments.set(Some(page.items));
                }
                Err(failure) => error.set(Some(failure.message)),
            }
        });
    });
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
    let project_for_actions = project_id.clone();
    let project_for_links = project_id.clone();
    view! {
        <Shell title="Experiments" project_id=project_for_shell>
            <div class="page">
                <PageHead
                    title="Experiments"
                    sub="Test offerings, prices, trials and paywalls against each other. Each customer always sees the same variant; results compare conversion, revenue and retention with 95% intervals."
                    actions=view! {
                        {move || can_edit().then(|| view! {
                            <Menu
                                label="New experiment".to_string()
                                text="New experiment".to_string()
                                variant="dark"
                                items={
                                    let mut items = vec![
                                        MenuItem::action("Create from scratch", "plus", Callback::new({
                                            let project = project_for_actions.clone();
                                            move |_| { let _ = web_sys::window().and_then(|window| window.location().set_href(&format!("/projects/{project}/experiments/new")).ok()); }
                                        })),
                                        MenuItem { disabled: true, hint: Some("FullRevenue AI is not available here."), ..MenuItem::action("Create with FullRevenue AI", "spark", Callback::new(|_| ())) },
                                        MenuItem::separator(),
                                    ];
                                    for (id, icon, name, _) in STARTERS {
                                        let project = project_for_actions.clone();
                                        let id = *id;
                                        items.push(MenuItem::action(name, icon, Callback::new(move |_| {
                                            let _ = web_sys::window().and_then(|window| window.location().set_href(&format!("/projects/{project}/experiments/new?type={id}")).ok());
                                        })));
                                    }
                                    items
                                }
                            />
                        })}
                    }.into_any()
                />
                {move || error.get().map(|message| view! { <div class="banner err" role="alert">{message}</div> })}
                {move || experiments.get().is_none().then(|| view! { <div class="panel pb subtle">"Loading…"</div> })}
                {move || experiments.get().map(|rows| {
                    if rows.is_empty() {
                        return view! {
                            <section class="panel xp-empty">
                                <div class="pb">
                                    <h2>"Start with a proven test"</h2>
                                    <p class="section-sub">"Pick what to test. FullRevenue fills in the metrics and helps you make the treatment offering from the one you have."</p>
                                    <div class="xp-cats">
                                        {STARTERS.iter().map(|(id, icon, name, hint)| view! {
                                            <a class="card xp-cat" href=format!("/projects/{project_for_links}/experiments/new?type={id}")>
                                                <span class="card-h"><Icon name=*icon /><b>{*name}</b><Icon name="arrow" /></span>
                                                <p>{*hint}</p>
                                            </a>
                                        }).collect_view()}
                                    </div>
                                    <div class="xp-row">
                                        <a class="btn btn-line" href=format!("/projects/{project_for_links}/experiments/new")><Icon name="plus" />"Start from scratch"</a>
                                        <button type="button" class="btn btn-line"><Icon name="spark" class="i gold" />"Create with FullRevenue AI"</button>
                                    </div>
                                </div>
                            </section>
                        }.into_any();
                    }
                    view! {
                        <>
                            <section class="panel" aria-labelledby="xp-order">
                                <div class="ph"><b id="xp-order">"Enrollment order"</b><span class="link subtle">"A customer joins the first running experiment that accepts them"</span></div>
                                <ol class="xp-list">
                                    {rows.iter().filter(|experiment| experiment.status != "stopped").map(|experiment| {
                                        let status = experiment.status.clone();
                                        let tone = if status == "running" { "up" } else if status == "paused" { "gold" } else { "muted" };
                                        let label = if status == "running" { "Running" } else if status == "paused" { "Paused" } else { "Draft" };
                                        view! {
                                            <li class="xp-item">
                                                <span class="pos mono"></span>
                                                <a class="xp-item-main" href=format!("/projects/{project_for_links}/experiments/{}", crate::fmt::encode_uri_component(&experiment.id))>
                                                    <b>{experiment.name.clone()}</b>
                                                    <small>{experiment.kind.clone()}" · "{experiment.variants.len()}" variants · "{experiment.enrollment.clone()}" · "{experiment.enrollment_percent}"%"</small>
                                                </a>
                                                <span class="mono xp-count">{crate::fmt::int(experiment.enrolled_customers.unwrap_or(0.0))}" customers"</span>
                                                <Tag tone=tone>{label}</Tag>
                                            </li>
                                        }
                                    }).collect_view()}
                                </ol>
                            </section>
                            {rows.iter().any(|experiment| experiment.status == "stopped").then(|| view! {
                                <section aria-label="Stopped experiments">
                                    <h2 class="xp-h2">"Stopped"</h2>
                                    <div class="panel tbl"><table><thead><tr><th>"Experiment"</th><th>"Type"</th><th>"Customers"</th><th>"Stopped"</th></tr></thead><tbody>
                                        {rows.iter().filter(|experiment| experiment.status == "stopped").map(|experiment| view! { <tr><td>{experiment.name.clone()}</td><td>{experiment.kind.clone()}</td><td class="amt">{crate::fmt::int(experiment.enrolled_customers.unwrap_or(0.0))}</td><td class="subtle">{crate::fmt::date(experiment.stopped_at.unwrap_or(experiment.created_at))}</td></tr> }).collect_view()}
                                    </tbody></table></div>
                                </section>
                            })}
                        </>
                    }.into_any()
                })}
            </div>
        </Shell>
    }
}
