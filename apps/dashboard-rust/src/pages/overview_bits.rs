//! The Overview's AI pieces, ported from `apps/dashboard/src/pages/ai/OverviewBits.tsx`: the Ask
//! bar (a 44px hairline box, `/` focuses it from anywhere on the page) and Growth insights (the
//! weekly recommendations, the email digest switch and the Write/Refresh button).
//!
//! The bar does not start a conversation yet: this dashboard has no assistant page, so submitting
//! only prevents the form's default. The insight cards' "Ask about this" and "Open" keep React's
//! markup and point at the assistant route, which the router sends back to the Overview.

use leptos::html;
use leptos::prelude::*;
use leptos_router::hooks::use_navigate;
use leptos_router::NavigateOptions;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::spawn_local;

use crate::api;
use crate::components::icons::Icon;
use crate::fmt;

/// `GET /v2/projects/{id}/ai`, what the bar needs (`AiStatus` in `pages/ai/data.ts`).
#[derive(Clone, Debug, Default, serde::Deserialize)]
struct AiStatus {
    #[serde(default)]
    configured: bool,
    #[serde(default)]
    available: bool,
    #[serde(default)]
    reason: Option<String>,
}

/// `GET /v2/projects/{id}/ai/insights` (`InsightsResp` in `OverviewBits.tsx`).
#[derive(Clone, Debug, Default, serde::Deserialize)]
struct InsightsResponse {
    #[serde(default)]
    available: bool,
    #[serde(default)]
    status: String,
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    insights_week: Option<String>,
    #[serde(default)]
    stale: bool,
    #[serde(default)]
    generated_at: Option<f64>,
    #[serde(default)]
    insights: Vec<Insight>,
    #[serde(default)]
    can_refresh: bool,
    #[serde(default)]
    digest: Digest,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
struct Digest {
    #[serde(default)]
    available: bool,
    #[serde(default)]
    subscribed: Option<bool>,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
struct Insight {
    #[serde(default)]
    id: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    finding: String,
    #[serde(default)]
    recommendation: String,
    #[serde(default)]
    numbers: Vec<InsightNumber>,
    #[serde(default)]
    link: String,
    #[serde(default)]
    ask: String,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
struct InsightNumber {
    #[serde(default)]
    label: String,
    #[serde(default)]
    unit: String,
    #[serde(default)]
    value: Option<f64>,
    #[serde(default)]
    change_pct: Option<f64>,
    #[serde(default)]
    window: String,
    #[serde(default)]
    lower_is_better: Option<bool>,
}

/// `numText`: dollars with two decimals under $100, percentages with one, counts grouped.
fn num_text(number: &InsightNumber) -> String {
    let Some(value) = number.value else {
        return "n/a".to_string();
    };
    match number.unit.as_str() {
        "$" => fmt::usd_locale(value, value.abs() < 100.0),
        "%" => format!("{value:.1}%"),
        _ => fmt::int(value),
    }
}

/// `weekLabel`: "2026-11-30" → "Nov 30" in UTC.
fn week_label(week: &str) -> String {
    let mut parts = week.split('-');
    let _year = parts.next();
    let month = parts
        .next()
        .and_then(|m| m.parse::<usize>().ok())
        .and_then(|m| m.checked_sub(1));
    let day = parts.next().and_then(|d| d.parse::<u32>().ok());
    match (month, day) {
        (Some(month), Some(day)) => {
            const MONTHS: [&str; 12] = [
                "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
            ];
            format!("{} {day}", MONTHS.get(month).copied().unwrap_or(""))
        }
        _ => week.to_string(),
    }
}

/// The label of an insight number, without its parenthetical or its colon (`n.label.replace(…)`).
fn number_label(label: &str) -> String {
    let without_parens = match label.find(" (") {
        Some(index) => &label[..index],
        None => label,
    };
    match without_parens.find(':') {
        Some(index) => without_parens[..index].to_string(),
        None => without_parens.to_string(),
    }
}

/// The Overview's Ask bar (`AskBar` in `pages/ai/OverviewBits.tsx`).
#[component]
pub fn AskBar(project_id: String) -> impl IntoView {
    let status = RwSignal::new(None::<AiStatus>);
    let query = RwSignal::new(String::new());
    let input = NodeRef::<html::Input>::new();
    let goto = RwSignal::new(None::<String>);
    let navigate = use_navigate();

    let project = project_id.clone();
    Effect::new(move |_| {
        let path = format!("/v2/projects/{project}/ai");
        spawn_local(async move {
            if let Ok(answer) = api::get::<AiStatus>(&path).await {
                status.set(Some(answer));
            }
        });
    });

    Effect::new(move |_| {
        if let Some(path) = goto.get() {
            navigate(&path, NavigateOptions::default());
        }
    });

    // `/` focuses the bar from anywhere on the page, unless a field already has the keys.
    let handle =
        window_event_listener(leptos::ev::keydown, move |event: web_sys::KeyboardEvent| {
            if event.key() != "/" || event.meta_key() || event.ctrl_key() || event.alt_key() {
                return;
            }
            let typing = event
                .target()
                .and_then(|target| target.dyn_into::<web_sys::HtmlElement>().ok())
                .map(|element| {
                    let tag = element.tag_name();
                    tag == "INPUT" || tag == "TEXTAREA" || element.is_content_editable()
                })
                .unwrap_or(false);
            if typing {
                return;
            }
            event.prevent_default();
            if let Some(input) = input.get_untracked() {
                let _ = input.focus();
            }
        });
    on_cleanup(move || handle.remove());

    let unavailable = move || status.get().filter(|status| !status.available);
    let path = format!("/projects/{project_id}/ai");
    view! {
        {move || match unavailable() {
            Some(status) => {
                let path = path.clone();
                let reason = if status.configured {
                    status.reason.unwrap_or_default()
                } else {
                    "FullRevenue AI is off on this server. Set a model key to turn it on.".to_string()
                };
                view! {
                    <button type="button" class="ask" on:click=move |_| goto.set(Some(path.clone())) aria-label="FullRevenue AI">
                        <Icon name="spark" />
                        <span class="q">{reason}</span>
                    </button>
                }
                .into_any()
            }
            None => view! {
                <form class="ask ask-live" role="search" aria-label="Ask FullRevenue AI" on:submit={
                    let project = project_id.clone();
                    move |event: web_sys::SubmitEvent| {
                        event.prevent_default();
                        let text = query.get_untracked().trim().to_string();
                        if text.is_empty() {
                            return;
                        }
                        let project = project.clone();
                        spawn_local(async move {
                            if let Ok(id) = crate::pages::ai::start_conversation(&project, &text).await {
                                goto.set(Some(format!("/projects/{project}/ai/{id}")));
                            }
                        });
                    }
                }>
                    <Icon name="spark" />
                    <input
                        node_ref=input
                        class="q"
                        aria-label="Ask about insights or growth opportunities"
                        placeholder="Ask about insights or growth opportunities. \"Why did trial conversion drop this week?\""
                        prop:value=move || query.get()
                        on:input=move |event| query.set(event_target_value(&event))
                    />
                    <kbd>"/"</kbd>
                </form>
            }
            .into_any(),
        }}
    }
}

/// Growth insights: the week's recommendations, the digest switch and the write/refresh button
/// (`GrowthInsights` in `pages/ai/OverviewBits.tsx`).
#[component]
pub fn GrowthInsights(project_id: String) -> impl IntoView {
    let data = RwSignal::new(None::<InsightsResponse>);
    let busy = RwSignal::new(false);
    let goto = RwSignal::new(None::<String>);
    let navigate = use_navigate();

    let project = project_id.clone();
    Effect::new(move |_| {
        let path = format!("/v2/projects/{project}/ai/insights");
        spawn_local(async move {
            if let Ok(answer) = api::get::<InsightsResponse>(&path).await {
                data.set(Some(answer));
            }
        });
    });

    Effect::new(move |_| {
        if let Some(path) = goto.get() {
            navigate(&path, NavigateOptions::default());
        }
    });

    let project_for_refresh = project_id.clone();
    let refresh = move |_| {
        if busy.get_untracked() {
            return;
        }
        busy.set(true);
        let path = format!("/v2/projects/{project_for_refresh}/ai/insights/refresh");
        spawn_local(async move {
            if let Ok(answer) =
                api::post::<InsightsResponse, _>(&path, &serde_json::json!({})).await
            {
                data.set(Some(answer));
            }
            busy.set(false);
        });
    };

    let toggle_digest = move |on: bool| {
        data.update(|current| {
            if let Some(current) = current {
                current.digest.subscribed = Some(on);
            }
        });
        spawn_local(async move {
            let _ = api::post::<serde_json::Value, _>(
                "/auth/me",
                &serde_json::json!({ "insights_emails": on }),
            )
            .await;
        });
    };

    let ai_path = format!("/projects/{project_id}/ai");
    view! {
        {move || {
            data.get()
                .filter(|answer| answer.available)
                .map(|answer| {
                    let running = busy.get() || answer.status == "running";
                    let next_at = if answer.status == "ready" && !answer.stale {
                        answer.generated_at.map(|generated| generated + 3_600_000.0).unwrap_or(0.0)
                    } else {
                        0.0
                    };
                    let wait = next_at > fmt::now_ms();
                    let title = wait.then(|| {
                        format!(
                            "Written {}. Refresh again after {}.",
                            fmt::time_h_m(answer.generated_at.unwrap_or(0.0)),
                            fmt::time_h_m(next_at)
                        )
                    });
                    let button_label = if running {
                        "Writing…"
                    } else if answer.insights.is_empty() {
                        "Write insights"
                    } else {
                        "Refresh"
                    };
                    let week = answer.insights_week.clone().map(|week| {
                        view! {
                            <span class="sub">
                                "week of " {week_label(&week)}
                                {answer.stale.then_some(" (last week)")}
                            </span>
                        }
                    });
                    let digest = (answer.digest.available && answer.digest.subscribed.is_some()).then(|| {
                        let checked = answer.digest.subscribed.unwrap_or(false);
                        view! {
                            <button
                                type="button"
                                role="switch"
                                aria-checked=checked.to_string()
                                class="sw"
                                on:click=move |_| toggle_digest(!checked)
                            >
                                <i></i>
                                "Email me weekly"
                            </button>
                        }
                    });
                    let refresh_handler = refresh.clone();
                    let refresh_button = answer.can_refresh.then(move || {
                        view! {
                            <button type="button" class="btn btn-line" disabled=running || wait title=title on:click=refresh_handler>
                                <Icon name="refresh" />
                                {button_label}
                            </button>
                        }
                    });
                    let error = (answer.status == "error").then(|| answer.error.clone()).flatten().map(|message| {
                        view! {
                            <div class="banner err" role="alert" style="border:0;border-bottom:1px solid var(--border)">
                                "This week's insights could not be written: " {message}
                            </div>
                        }
                    });
                    let empty = answer.insights.is_empty().then(|| {
                        if running {
                            view! { <div class="ins-empty" aria-live="polite"><span class="sk line"></span></div> }.into_any()
                        } else {
                            view! {
                                <div class="ins-empty">
                                    <span>
                                        "FullRevenue AI reads your charts each Monday and suggests 3 to 5 things to act on, with the numbers behind them."
                                        {answer.can_refresh.then_some(" Write this week's now.")}
                                    </span>
                                </div>
                            }
                            .into_any()
                        }
                    });
                    let list = (!answer.insights.is_empty()).then(|| {
                        let items = answer
                            .insights
                            .clone()
                            .into_iter()
                            .map(|insight| {
                                let numbers = insight
                                    .numbers
                                    .iter()
                                    .map(|number| {
                                        let good = number.change_pct.map(|change| {
                                            if number.lower_is_better.unwrap_or(false) {
                                                change < 0.0
                                            } else {
                                                change > 0.0
                                            }
                                        });
                                        let change = number.change_pct.map(|change| {
                                            let tone = match good {
                                                Some(true) => "d up",
                                                Some(false) => "d down",
                                                None => "d",
                                            };
                                            let sign = if change > 0.0 {
                                                "+"
                                            } else if change < 0.0 {
                                                "−"
                                            } else {
                                                ""
                                            };
                                            view! { <span class=tone>{format!("{sign}{:.1}%", change.abs())}</span> }
                                        });
                                        view! {
                                            <span class="ins-num" title=format!("{}: {}", number.label, number.window)>
                                                <span class="l">{number_label(&number.label)}</span>
                                                <b>{num_text(number)}</b>
                                                {change}
                                            </span>
                                        }
                                    })
                                    .collect_view();
                                let ask = insight.ask.clone();
                                let link = insight.link.clone();
                                let ai_path = ai_path.clone();
                                view! {
                                    <li class="ins-i" data-insight=insight.id>
                                        <div style="min-width:0">
                                            <h3>{insight.title}</h3>
                                            <div class="ins-nums">{numbers}</div>
                                            <p>{insight.finding}</p>
                                            <p class="do"><b>"Do"</b>{insight.recommendation}</p>
                                        </div>
                                        <div class="ins-go">
                                            <a class="btn btn-line" href=link>"Open"</a>
                                            <button type="button" class="btn btn-ghost" on:click=move |_| {
                                                let _ = &ask;
                                                goto.set(Some(ai_path.clone()));
                                            }>"Ask about this"</button>
                                        </div>
                                    </li>
                                }
                            })
                            .collect_view();
                        view! { <ol class="ins-list">{items}</ol> }
                    });
                    view! {
                        <section class="ins" aria-label="Growth insights" data-testid="growth-insights" aria-busy=running.to_string()>
                            <div class="ins-h">
                                <b>
                                    <Icon name="spark" />
                                    "Growth insights"
                                    {week}
                                </b>
                                <div class="r">
                                    {digest}
                                    {refresh_button}
                                </div>
                            </div>
                            {error}
                            {empty}
                            {list}
                        </section>
                    }
                })
        }}
    }
}
