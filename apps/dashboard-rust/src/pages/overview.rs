//! Overview: the six live metric cards, the Ask bar, growth insights, recent transactions and setup
//! health, all wired to the endpoints the React page reads. Layout, classes and behaviour follow
//! `apps/dashboard/src/pages/Overview.tsx`: the period selector, the sandbox switch, the cards with
//! their sparklines and change, the AI pieces (`pages/ai/OverviewBits.tsx`) and the two bottom
//! panels (`overview_panels.rs`). Nothing on the page is placeholder data.

use std::collections::HashMap;

use leptos::prelude::*;
use leptos_router::hooks::{use_location, use_navigate};
use leptos_router::NavigateOptions;
use wasm_bindgen_futures::spawn_local;

use crate::api;
use crate::components::icons::Icon;
use crate::fmt::{self, encode_uri_component};
use crate::pages::overview_bits::{AskBar, GrowthInsights};
use crate::pages::overview_panels::{RecentTransactions, SetupHealthPanel};
use crate::pages::shell::{current_path, ServerUnavailable, Shell};
use crate::session::Session;

#[derive(Clone, Debug, serde::Deserialize)]
struct Metric {
    id: String,
    #[serde(default)]
    value: f64,
}

#[derive(Clone, Debug, serde::Deserialize)]
struct MetricsResponse {
    #[serde(default)]
    metrics: Vec<Metric>,
}

#[derive(Clone, Debug, serde::Deserialize)]
struct History {
    #[serde(default)]
    value: f64,
    #[serde(default)]
    previous_value: Option<f64>,
    #[serde(default)]
    values: Option<Vec<HistoryPoint>>,
}

#[derive(Clone, Debug, serde::Deserialize)]
struct HistoryPoint {
    #[serde(default)]
    value: f64,
}

#[derive(Clone, Copy)]
struct CardDef {
    id: &'static str,
    label: &'static str,
    icon: &'static str,
    /// Stock metrics (trials, subscriptions, MRR) keep the overview value for every period; the others
    /// follow the chosen window at 7, 90 and 365 days.
    stock: bool,
    money: bool,
    define: &'static str,
    chart: &'static str,
}

/// `CARDS` in `pages/Overview.tsx`, in the same order.
const CARDS: &[CardDef] = &[
    CardDef {
        id: "active_trials",
        label: "Active trials",
        icon: "hourglass",
        stock: true,
        money: false,
        define: "Trials that currently give access, including cancelled trials that have not ended yet.",
        chart: "trials",
    },
    CardDef {
        id: "active_subscriptions",
        label: "Active subscriptions",
        icon: "box",
        stock: true,
        money: false,
        define: "Paid subscriptions that currently give access, including cancelled ones that have not ended and ones in a grace period. Trials and granted entitlements are not counted.",
        chart: "actives",
    },
    CardDef {
        id: "mrr",
        label: "MRR",
        icon: "refresh",
        stock: true,
        money: true,
        define: "Monthly recurring revenue: each active paid subscription's price, normalised to one month, in your display currency.",
        chart: "mrr",
    },
    CardDef {
        id: "revenue",
        label: "Revenue",
        icon: "dollar",
        stock: false,
        money: true,
        define: "Gross revenue from purchases and renewals in the period, minus refunds, in your display currency.",
        chart: "revenue",
    },
    CardDef {
        id: "new_customers",
        label: "New customers",
        icon: "userplus",
        stock: false,
        money: false,
        define: "App user IDs first seen in the period. Aliases of one customer count once.",
        chart: "customers_new",
    },
    CardDef {
        id: "active_users",
        label: "Active customers",
        icon: "customers",
        stock: false,
        money: false,
        define: "Customers whose app contacted FullRevenue in the period. Aliases of one customer count once.",
        chart: "customers_active",
    },
];

#[derive(Clone, Copy)]
struct Period {
    value: &'static str,
    label: &'static str,
    days: u32,
    words: &'static str,
}

/// `PERIODS` in `pages/Overview.tsx`.
const PERIODS: &[Period] = &[
    Period {
        value: "7d",
        label: "7D",
        days: 7,
        words: "7 days",
    },
    Period {
        value: "28d",
        label: "28D",
        days: 28,
        words: "28 days",
    },
    Period {
        value: "90d",
        label: "90D",
        days: 90,
        words: "90 days",
    },
    Period {
        value: "12m",
        label: "12M",
        days: 365,
        words: "12 months",
    },
];

/// The page. The project id comes from the route, in a closure so a project switch rebuilds the page.
///
/// Nothing mounts before `/auth/config` says `signed_in: true`: a signed-out visitor (an old
/// bookmark, a link in an email) is sent to sign in and comes back here, before any page asks the
/// API for data it would refuse with 401, which the browser logs as a console error
/// (`RequireAuth` in `apps/dashboard/src/main.tsx`).
#[component]
pub fn OverviewPage() -> impl IntoView {
    let session = expect_context::<Session>();
    let params = leptos_router::hooks::use_params_map();
    let location = use_location();
    let navigate = use_navigate();
    let redirected = RwSignal::new(false);

    Effect::new(move |_| {
        if redirected.get_untracked() {
            return;
        }
        // Wait for `/auth/config` before deciding, then trust the live session (the config answer is
        // from before a login that happened in this page load).
        if session.config.get().is_none() {
            return;
        }
        if !session.signed_in() {
            redirected.set(true);
            let next = current_path(&location);
            navigate(
                &format!("/login?next={}", encode_uri_component(&next)),
                NavigateOptions {
                    replace: true,
                    ..Default::default()
                },
            );
        }
    });

    view! {
        {move || {
            if session.signed_in() {
                let id = params.read().get("id").unwrap_or_default();
                view! { <Overview project_id=id /> }.into_any()
            } else if session.config_error.get().is_some() {
                view! { <ServerUnavailable /> }.into_any()
            } else {
                ().into_any()
            }
        }}
    }
}

#[component]
fn Overview(project_id: String) -> impl IntoView {
    let sandbox = RwSignal::new(false);
    let period = RwSignal::new("28d");
    let period_of = move || {
        PERIODS
            .iter()
            .find(|p| p.value == period.get())
            .copied()
            .unwrap_or(PERIODS[1])
    };
    let env = move || {
        if sandbox.get() {
            "sandbox"
        } else {
            "production"
        }
    };

    let when = move || {
        let period = period_of();
        if period.days == 28 {
            "last 28 days compared with the 28 days before".to_string()
        } else {
            format!(
                "last {} compared with the {} before",
                period.words, period.words
            )
        }
    };

    let overview = RwSignal::new(None::<Vec<Metric>>);
    let histories = RwSignal::new(HashMap::<&'static str, History>::new());
    let error = RwSignal::new(None::<String>);
    let reload = RwSignal::new(0_u32);

    let project_for_data = project_id.clone();
    Effect::new(move |_| {
        let environment = env();
        let days = period_of().days;
        let _ = reload.get();
        overview.set(None);
        histories.set(HashMap::new());
        error.set(None);
        let project = project_for_data.clone();
        let project_for_history = project.clone();
        let days = days.to_string();
        spawn_local(async move {
            let path = format!("/v2/projects/{project}/metrics/overview");
            match api::get_query::<MetricsResponse>(&path, &[("environment", environment)]).await {
                Ok(response) => overview.set(Some(response.metrics)),
                Err(failure) => error.set(Some(failure.message)),
            }
        });
        for card in CARDS {
            let path = format!("/v2/projects/{project_for_history}/metrics/history");
            let id = card.id;
            let days = days.clone();
            spawn_local(async move {
                let query = [
                    ("metric", id),
                    ("days", days.as_str()),
                    ("environment", environment),
                ];
                if let Ok(history) = api::get_query::<History>(&path, &query).await {
                    histories.update(|map| {
                        map.insert(id, history);
                    });
                }
            });
        }
    });

    let value_of = move |card: &'static CardDef| -> Option<f64> {
        let base = overview
            .get()?
            .iter()
            .find(|metric| metric.id == card.id)
            .map(|metric| metric.value)?;
        if card.stock || period_of().days == 28 {
            Some(base)
        } else {
            histories.get().get(card.id).map(|history| history.value)
        }
    };
    let context_of = move |card: &'static CardDef| -> String {
        if card.id == "mrr" {
            "monthly recurring revenue".to_string()
        } else if card.stock {
            "in total".to_string()
        } else {
            format!("last {}", period_of().words)
        }
    };
    let project_for_shell = project_id.clone();
    let project_for_ask = project_id.clone();
    let project_for_cards = project_id.clone();
    let project_for_insights = project_id.clone();
    let project_for_panels = project_id.clone();

    view! {
        <Shell title="Overview" project_id=project_for_shell>
            <div class="page">
                <div class="head">
                    <div>
                        <h1>"Overview"</h1>
                        <p>{move || format!("All apps · USD · {}", when())}</p>
                    </div>
                    <div class="actions">
                        <div class="seg" role="group" aria-label="Period">
                            {PERIODS
                                .iter()
                                .map(|option| {
                                    let value = option.value;
                                    view! {
                                        <button
                                            type="button"
                                            aria-pressed=move || (period.get() == value).to_string()
                                            on:click=move |_| period.set(value)
                                        >
                                            {option.label}
                                        </button>
                                    }
                                })
                                .collect_view()}
                        </div>
                        <button
                            type="button"
                            role="switch"
                            aria-checked=move || sandbox.get().to_string()
                            class="sw"
                            on:click=move |_| sandbox.set(!sandbox.get_untracked())
                        >
                            <i></i>
                            "Sandbox data"
                        </button>
                    </div>
                </div>

                <AskBar project_id=project_for_ask />

                {move || match error.get() {
                    Some(message) => {
                        view! {
                            <div class="banner err" role="alert" style="align-items:center">
                                <span style="flex:1">"Could not load the metrics: " {message} "."</span>
                                <button type="button" class="btn btn-line" on:click=move |_| reload.update(|n| *n += 1)>"Retry"</button>
                            </div>
                        }
                        .into_any()
                    }
                    None => {
                        let project_for_cards = project_for_cards.clone();
                        view! {
                <section
                    class="grid"
                    aria-label="Key metrics"
                    aria-busy=move || (overview.get().is_none() && error.get().is_none()).to_string()
                >
                    {CARDS
                        .iter()
                        .map(|card| {
                            let id = card.id;
                            let label = card.label;
                            let money = card.money;
                            let stock = card.stock;
                            let project = project_for_cards.clone();
                            let chart = format!("/projects/{project}/charts/{}", card.chart);
                            let chart_for_href = chart.clone();
                            let value = move || value_of(card);
                            let context = move || context_of(card);
                            let history = move || histories.get().get(id).cloned();
                            view! {
                                <article class="m" title=card.define data-metric=id>
                                    <div class="lab">
                                        <a
                                            href=move || {
                                                if sandbox.get() {
                                                    format!("{chart_for_href}?env=sandbox")
                                                } else {
                                                    chart_for_href.clone()
                                                }
                                            }
                                            class="ul"
                                            title=format!("Open the {label} chart")
                                        >
                                            {label}
                                        </a>
                                        <Icon name=card.icon />
                                    </div>
                                    {move || match value() {
                                        Some(amount) => {
                                            if money {
                                                let (whole, cents) = fmt::usd_parts(amount);
                                                let cents = (cents != "00").then(|| view! { <small>"." {cents}</small> });
                                                view! { <div class="v">{whole}{cents}</div> }.into_any()
                                            } else {
                                                view! { <div class="v">{fmt::int(amount)}</div> }.into_any()
                                            }
                                        }
                                        None => view! { <span class="sk num"></span> }.into_any(),
                                    }}
                                    <div class="meta">
                                        {move || {
                                            let (Some(amount), Some(history)) = (value(), history()) else {
                                                return ().into_any();
                                            };
                                            let Some(previous) = history.previous_value else {
                                                return ().into_any();
                                            };
                                            if previous == 0.0 || amount == previous {
                                                return ().into_any();
                                            }
                                            let words = period_of().words;
                                            let text = if money { fmt::usd(previous) } else { fmt::int(previous) };
                                            let title = if stock {
                                                format!("{text} {words} ago")
                                            } else {
                                                format!("{text} in the {words} before")
                                            };
                                            let tone = if amount > previous { "d up" } else { "d down" };
                                            view! { <span class=tone title=title>{fmt::percent_change(amount, previous)}</span> }.into_any()
                                        }}
                                        <span>{context}</span>
                                    </div>
                                    {move || match history() {
                                        Some(history) => match history.values {
                                            Some(points) if points.len() > 1 => {
                                                let values = points.iter().map(|point| point.value).collect::<Vec<_>>();
                                                sparkline(&values)
                                            }
                                            _ => view! {
                                                <div class="nohist">"No daily history: only each customer's latest visit is stored."</div>
                                            }
                                            .into_any(),
                                        },
                                        None => view! { <span class="sk" style="height:44px;margin-top:10px"></span> }.into_any(),
                                    }}
                                </article>
                            }
                        })
                        .collect_view()}
                </section>
                        }
                        .into_any()
                    }
                }}

                <GrowthInsights project_id=project_for_insights />

                <div class="two ov-two">
                    <RecentTransactions project_id=project_for_panels.clone() sandbox=sandbox />
                    <SetupHealthPanel project_id=project_for_panels />
                </div>
            </div>
        </Shell>
    }
}

/// The sparkline of `components/ui.tsx`: a 300×44 path with the gold square on the last point.
pub(crate) fn sparkline(values: &[f64]) -> AnyView {
    if values.len() < 2 {
        return view! { <svg class="sp" viewBox="0 0 300 44" aria-hidden="true"></svg> }.into_any();
    }
    let width = 300.0_f64;
    let height = 44.0_f64;
    let min = values.iter().copied().fold(f64::INFINITY, f64::min);
    let max = values.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let span = if (max - min) == 0.0 { 1.0 } else { max - min };
    let last = values.len() - 1;
    let points = values
        .iter()
        .enumerate()
        .map(|(index, value)| {
            let x = index as f64 * width / last as f64;
            let y = height - 3.0 - ((value - min) / span) * (height - 8.0);
            (x, y)
        })
        .collect::<Vec<_>>();
    let line = points
        .iter()
        .enumerate()
        .map(|(index, (x, y))| format!("{}{x:.1} {y:.1}", if index == 0 { "M" } else { "L" }))
        .collect::<Vec<_>>()
        .join(" ");
    let fill = format!("{line} L{width} {height} L0 {height} Z");
    let (end_x, end_y) = points.last().copied().unwrap_or((0.0, 0.0));
    let square_x = end_x - 6.0;
    let square_y = end_y - 3.0;
    view! {
        <svg class="sp" viewBox="0 0 300 44" preserveAspectRatio="none" aria-hidden="true">
            <path d=fill fill="var(--spark-fill)"></path>
            <path d=line fill="none" stroke="var(--spark)" stroke-width="1.25" vector-effect="non-scaling-stroke"></path>
            <rect x=square_x y=square_y width="6" height="6" fill="var(--accent)"></rect>
        </svg>
    }
    .into_any()
}
