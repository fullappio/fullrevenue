//! AI growth insights (`prd/attribution-benchmarks-insights` §3): the weekly digest a project's
//! Refresh writes.
//!
//! Ported from `apps/server/src/services/insights/pack.ts` and `generate.ts`. The server computes
//! this week's numbers itself (never the model), the model picks 3 to 5 recommendations that must
//! cite those numbers by id, and the answer is checked before anything is stored: unknown ids are
//! dropped, the real values and links are attached from the pack, and one `ai_insights` row per
//! project and ISO week (Monday, UTC) holds the result.
//!
//! Like the TypeScript this is read-only: the model may call the assistant's read tools (through
//! the in-process API, as the person who asked or the project's owner) for its first three steps of
//! at most six, then must answer; the system prompt is the assistant's own instructions followed by
//! the insights task.
//!
//! The weekly email (`services/insights/digest.ts`): from Monday 06:00 UTC, [`run_insights_digest`]
//! handles one project a tick — a ready digest this week's Refresh wrote but never emailed, else a
//! project due its week (generated as its owner, then emailed). [`email_digest`] sends one mail per
//! admin with the digest on, stamps `ai_insights.emailed_at` first so two ticks never email twice,
//! and carries the signed `/auth/insights/unsubscribe?token=…` link (`insights_public.rs`) and its
//! one-click headers. `insightsDigestEmail` is ported from `apps/server/src/mail/templates.ts`.

use std::collections::HashMap;

use chrono::{DateTime, Datelike, Utc};
use fr_assistant::{
    ChatMessage, ProviderEvent, StreamDecoder,
    history::ChatRole,
    prompt::{PromptContext, instructions},
    providers::ModelRequest,
};
use fr_charts::benchmarks::{ALL, BENCHMARK_METRICS, Better, K_ANONYMITY, compare_to_peers};
use fr_charts::catalog::chart_def;
use fr_charts::compute::{ChartOutput, ChartRequest};
use fr_charts::run::{RunOptions, run_chart};
use fr_charts::time::Resolution;
use fr_core::js::js_round;
use fr_db::charts::{ChartLoadOptions, ChartSources};
use fr_db::{Client, benchmarks as bench_db};
use futures::StreamExt;
use serde_json::{Value, json};

use super::V2Error;
use crate::{AppState, OutgoingMail};

/// The TypeScript's `MIN_INSIGHTS`/`MAX_INSIGHTS`: at least three recommendations, at most five.
pub(crate) const MIN_INSIGHTS: usize = 3;
pub(crate) const MAX_INSIGHTS: usize = 5;
/// Output tokens per model step (reasoning spends from the same budget).
pub(crate) const INSIGHTS_MAX_OUTPUT_TOKENS: u32 = 16_000;

const DAY: i64 = 86_400_000;

/// `weekOf(now)`: the Monday of this week, `YYYY-MM-DD`.
pub(crate) fn week_of(now: DateTime<Utc>) -> String {
    let date = now.date_naive();
    let monday = date - chrono::Duration::days(date.weekday().num_days_from_monday() as i64);
    monday.format("%Y-%m-%d").to_string()
}

fn r2(value: Option<f64>) -> Option<f64> {
    value.filter(|value| value.is_finite()).map(|value| {
        let rounded = js_round(value * 100.0) / 100.0;
        // JavaScript's `JSON.stringify(-0)` is `0`, and serde_json would print `-0.0`.
        if rounded == 0.0 { 0.0 } else { rounded }
    })
}

fn change(value: Option<f64>, previous: Option<f64>) -> Option<f64> {
    match (value, previous) {
        (Some(value), Some(previous)) if previous != 0.0 => {
            r2(Some(((value - previous) / previous.abs()) * 100.0))
        }
        _ => None,
    }
}

/// One number the model may cite.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PackItem {
    pub id: String,
    pub label: String,
    /// `$`, `%` or `#`.
    pub unit: &'static str,
    pub value: Option<f64>,
    pub previous: Option<f64>,
    pub change_pct: Option<f64>,
    /// What `value` and `previous` cover, in words.
    pub window: String,
    /// Lower is better (churn, refunds).
    pub lower_is_better: bool,
    /// A dashboard path in this project.
    pub link: String,
    /// Benchmarks: the peer median and where the project stands.
    pub peer_median: Option<f64>,
    pub standing: Option<String>,
}

impl PackItem {
    fn json(&self) -> Value {
        let mut object = json!({
            "id": self.id,
            "label": self.label,
            "unit": self.unit,
            "value": self.value,
            "previous": self.previous,
            "change_pct": self.change_pct,
            "window": self.window,
            "link": self.link,
        });
        if self.lower_is_better {
            object["lower_is_better"] = json!(true);
        }
        if let Some(peer_median) = self.peer_median {
            object["peer_median"] = json!(peer_median);
        }
        if let Some(standing) = &self.standing {
            object["standing"] = json!(standing);
        }
        object
    }

    /// What one insight stores of a cited item: the numbers, not the page it links to.
    fn number_json(&self) -> Value {
        let mut object = json!({
            "id": self.id,
            "label": self.label,
            "unit": self.unit,
            "value": self.value,
            "previous": self.previous,
            "change_pct": self.change_pct,
            "window": self.window,
        });
        if self.lower_is_better {
            object["lower_is_better"] = json!(true);
        }
        object
    }
}

/// The numbers pack the digest rests on (`InsightPack` in the TypeScript).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct InsightPack {
    pub project: String,
    pub computed_at: i64,
    pub currency: &'static str,
    pub items: Vec<PackItem>,
    pub has_revenue: bool,
}

impl InsightPack {
    fn json(&self) -> Value {
        json!({
            "project": self.project,
            "computed_at": self.computed_at,
            "currency": self.currency,
            "items": self.items.iter().map(PackItem::json).collect::<Vec<_>>(),
            "has_revenue": self.has_revenue,
        })
    }

    /// The JSON the model reads: the project, the currency and the items.
    fn prompt_json(&self) -> Value {
        json!({
            "project": self.project,
            "currency": self.currency,
            "items": self.items.iter().map(PackItem::json).collect::<Vec<_>>(),
        })
    }

    fn item(&self, id: &str) -> Option<&PackItem> {
        self.items.iter().find(|item| item.id == id)
    }
}

/// The chart runs one pack is built from.
struct Charts {
    input: fr_charts::model::ChartInput,
}

impl Charts {
    fn run(
        &self,
        name: &str,
        from: i64,
        to: i64,
        selectors: HashMap<String, String>,
    ) -> ChartOutput {
        let def = chart_def(name).unwrap_or_else(|| panic!("the {name} chart exists"));
        run_chart(
            def,
            self.input.clone(),
            &ChartRequest {
                resolution: Resolution::Day,
                range_start: from,
                range_end: to,
                expand: false,
                selectors,
                week_start: None,
            },
            &RunOptions::default(),
        )
        .output
    }

    /// The value at the end of a window: the last point of one daily bucket.
    fn last_of(&self, name: &str, at: i64) -> Option<f64> {
        let output = self.run(name, at - DAY, at, HashMap::new());
        output
            .series()
            .and_then(|series| series.points.last())
            .and_then(|point| point.values.first().copied().flatten())
    }

    /// The measures summed over every point of a window.
    fn sums(&self, name: &str, from: i64, to: i64) -> Vec<f64> {
        self.sums_with(name, from, to, HashMap::new())
    }

    fn sums_with(
        &self,
        name: &str,
        from: i64,
        to: i64,
        selectors: HashMap<String, String>,
    ) -> Vec<f64> {
        let output = self.run(name, from, to, selectors);
        let Some(series) = output.series() else {
            return Vec::new();
        };
        let mut sums = vec![0.0; series.measures.len()];
        for point in &series.points {
            for (index, value) in point.values.iter().enumerate() {
                if let Some(sum) = sums.get_mut(index) {
                    *sum += value.unwrap_or(0.0);
                }
            }
        }
        sums
    }
}

/// `buildInsightPack`: this week's numbers, computed from the project's own rows.
pub(crate) async fn build_pack(
    client: &Client,
    state: &AppState,
    project_id: &str,
    now: DateTime<Utc>,
) -> Result<InsightPack, V2Error> {
    let project = fr_db::insights::project(client, project_id)
        .await?
        .ok_or_else(|| {
            V2Error::new(
                axum::http::StatusCode::BAD_REQUEST,
                "parameter_error",
                "Project not found.",
            )
        })?;
    let today = (now.timestamp_millis() / DAY) * DAY;
    let iso = |at: i64| {
        DateTime::from_timestamp_millis(at)
            .unwrap_or_else(|| DateTime::from_timestamp_millis(0).expect("epoch"))
            .date_naive()
            .format("%Y-%m-%d")
            .to_string()
    };
    let input = fr_db::charts::load(
        client,
        &ChartLoadOptions {
            project_id: project_id.to_owned(),
            sandbox: false,
            now,
            currency: "USD".to_owned(),
            as_of: None,
            sources: ChartSources {
                sdk_types: vec!["rc_ads_ad_revenue".to_owned()],
                activity: None,
                refund_requests: false,
                attribute_keys: Vec::new(),
            },
        },
    )
    .await?;
    let charts = Charts { input };

    let base = format!("/projects/{project_id}");
    let window28 = "last 28 days vs the 28 days before";
    let current = (today - 28 * DAY, today);
    let previous = (today - 56 * DAY, today - 28 * DAY);
    let mut items: Vec<PackItem> = Vec::new();
    let mut item = |id: &str,
                    label: String,
                    unit: &'static str,
                    value: Option<f64>,
                    previous: Option<f64>,
                    window: &str,
                    lower_is_better: bool,
                    link: String| {
        let value = r2(value);
        let previous = r2(previous);
        items.push(PackItem {
            id: id.to_owned(),
            label,
            unit,
            value,
            previous,
            change_pct: change(value, previous),
            window: window.to_owned(),
            lower_is_better,
            link,
            peer_median: None,
            standing: None,
        });
    };

    // Stocks: the value at the end of each window.
    item(
        "mrr",
        "MRR".to_owned(),
        "$",
        charts.last_of("mrr", today),
        charts.last_of("mrr", current.0),
        "today vs 28 days ago",
        false,
        format!("{base}/charts/mrr"),
    );
    item(
        "active_subscriptions",
        "Active subscriptions".to_owned(),
        "#",
        charts.last_of("actives", today),
        charts.last_of("actives", current.0),
        "today vs 28 days ago",
        false,
        format!("{base}/charts/actives"),
    );
    // Flows: totals over each window.
    let total = |name: &str, window: (i64, i64)| -> Option<f64> {
        charts.sums(name, window.0, window.1).first().copied()
    };
    item(
        "revenue",
        "Revenue".to_owned(),
        "$",
        total("revenue", current),
        total("revenue", previous),
        window28,
        false,
        format!("{base}/charts/revenue"),
    );
    item(
        "new_customers",
        "New customers".to_owned(),
        "#",
        total("customers_new", current),
        total("customers_new", previous),
        window28,
        false,
        format!("{base}/charts/customers_new"),
    );
    item(
        "new_trials",
        "New trials".to_owned(),
        "#",
        total("trials_new", current),
        total("trials_new", previous),
        window28,
        false,
        format!("{base}/charts/trials_new"),
    );
    // Conversion: cohorts old enough for their 7-day window (or trial) to have finished.
    let cohort_current = (today - 35 * DAY, today - 7 * DAY);
    let cohort_previous = (today - 63 * DAY, today - 35 * DAY);
    let cohort_window = "customers first seen 35 to 7 days ago vs the 28 days before";
    let rate = |name: &str,
                window: (i64, i64),
                numerator: usize,
                denominator: usize,
                selectors: HashMap<String, String>|
     -> Option<f64> {
        let sums = charts.sums_with(name, window.0, window.1, selectors);
        match (
            sums.get(denominator).copied().unwrap_or(0.0),
            sums.get(numerator).copied(),
        ) {
            (denominator, Some(numerator)) if denominator != 0.0 => {
                Some((numerator / denominator) * 100.0)
            }
            _ => None,
        }
    };
    let timeframe = || {
        let mut selectors = HashMap::new();
        selectors.insert("conversion_timeframe".to_owned(), "7_days".to_owned());
        selectors
    };
    let trial_conversion = |window: (i64, i64)| -> Option<f64> {
        let sums = charts.sums("trial_conversion_rate", window.0, window.1);
        let finished = sums.get(1).copied().unwrap_or(0.0) - sums.get(3).copied().unwrap_or(0.0);
        if finished > 0.0 {
            Some((sums.get(2).copied().unwrap_or(0.0) / finished) * 100.0)
        } else {
            None
        }
    };
    item(
        "trial_conversion",
        "Trial conversion".to_owned(),
        "%",
        trial_conversion(cohort_current),
        trial_conversion(cohort_previous),
        "trials started 35 to 7 days ago vs the 28 days before",
        false,
        format!("{base}/charts/trial_conversion_rate"),
    );
    item(
        "initial_conversion",
        "Initial conversion (7 days)".to_owned(),
        "%",
        rate("initial_conversion", cohort_current, 1, 2, timeframe()),
        rate("initial_conversion", cohort_previous, 1, 2, timeframe()),
        cohort_window,
        false,
        format!("{base}/charts/initial_conversion"),
    );
    item(
        "conversion_to_paying",
        "Conversion to paying (7 days)".to_owned(),
        "%",
        rate("conversion_to_paying", cohort_current, 1, 2, timeframe()),
        rate("conversion_to_paying", cohort_previous, 1, 2, timeframe()),
        cohort_window,
        false,
        format!("{base}/charts/conversion_to_paying"),
    );

    // 28-day churn: subscriptions that churned in the window ÷ those active when it started.
    let churn = |window: (i64, i64)| -> Option<f64> {
        let output = charts.run("churn", window.0, window.1, HashMap::new());
        let series = output.series()?;
        let start = series.points.first()?.values.get(1).copied().flatten()?;
        if start == 0.0 {
            return None;
        }
        let churned = charts.sums("churn", window.0, window.1);
        Some((churned.get(2).copied().unwrap_or(0.0) / start) * 100.0)
    };
    item(
        "churn",
        "Churn (28 days)".to_owned(),
        "%",
        churn(current),
        churn(previous),
        &format!("subscriptions churned in the window ÷ active at its start, {window28}"),
        true,
        format!("{base}/charts/churn"),
    );
    let refunds = |window: (i64, i64)| -> Option<f64> {
        let sums = charts.sums("refund_rate", window.0, window.1);
        match (sums.get(1).copied().unwrap_or(0.0), sums.get(2).copied()) {
            (total, Some(refunded)) if total != 0.0 => Some((refunded / total) * 100.0),
            _ => None,
        }
    };
    item(
        "refund_rate",
        "Refund rate".to_owned(),
        "%",
        refunds((today - 90 * DAY, today)),
        refunds((today - 180 * DAY, today - 90 * DAY)),
        "transactions of the last 90 days vs the 90 days before",
        true,
        format!("{base}/charts/refund_rate"),
    );

    // Campaigns: customers first seen in the last 90 days by campaign, the top 5 by revenue.
    let report = fr_charts::attribution_report(
        &charts.input.clone(),
        &fr_charts::AttributionReportOptions {
            from: today - 90 * DAY,
            to: today + DAY,
            group_by: "campaign".to_owned(),
            media_source: None,
        },
    );
    let total_revenue_per_customer = report.total.revenue_per_customer;
    for (index, row) in report
        .rows
        .iter()
        .filter(|row| !row.key.is_empty())
        .take(5)
        .enumerate()
    {
        let value = r2(row.revenue_per_customer);
        let previous = r2(total_revenue_per_customer);
        items.push(PackItem {
            id: format!("campaign_{}", index + 1),
            label: format!(
                "Campaign \"{}\": revenue per new customer ({} customers, {} paying, ${} to date)",
                row.key, row.customers, row.paying_customers, row.revenue_to_date
            ),
            unit: "$",
            value,
            previous,
            change_pct: change(value, previous),
            window: "customers first seen in the last 90 days; compared with all new customers"
                .to_owned(),
            lower_is_better: false,
            link: format!(
                "{base}/attribution?group_by=campaign&start={}",
                iso(today - 90 * DAY)
            ),
            peer_median: None,
            standing: None,
        });
    }
    if report.rows.len() > 1
        && let Some(none) = report.rows.iter().find(|row| row.key.is_empty())
    {
        let value = (report.total.customers > 0)
            .then(|| {
                r2(Some(
                    (none.customers as f64 / report.total.customers as f64) * 100.0,
                ))
            })
            .flatten();
        items.push(PackItem {
            id: "unattributed".to_owned(),
            label: format!(
                "New customers without attribution ({} of {})",
                none.customers, report.total.customers
            ),
            unit: "%",
            value,
            previous: None,
            change_pct: None,
            window: "customers first seen in the last 90 days".to_owned(),
            lower_is_better: false,
            link: format!("{base}/attribution?group_by=media_source"),
            peer_median: None,
            standing: None,
        });
    }

    // Benchmarks, when the project shares (Cloud).
    if project.benchmarks_share && state.benchmarks_enabled() {
        let settings = bench_db::project_settings(client, project_id).await?;
        let category = settings.category.unwrap_or_else(|| ALL.to_owned());
        let own = bench_db::project_values(client, project_id, ALL, ALL).await?;
        let groups = bench_db::aggregates(client, &category, ALL, ALL).await?;
        let by_metric = bench_db::aggregates_by_metric(&groups);
        let k = state
            .benchmark_options()
            .and_then(|options| options.k)
            .unwrap_or(K_ANONYMITY)
            .max(2);
        let projects = groups
            .iter()
            .filter(|group| group.projects >= k)
            .map(|group| group.projects)
            .max()
            .unwrap_or(10);
        let own_metrics = own
            .as_ref()
            .map(|own| bench_db::parse_metric_values(&own.metrics));
        let (metrics, _) = compare_to_peers(own_metrics.as_ref(), &by_metric, Some(k));
        for comparison in metrics {
            let (Some(value), Some(peers)) = (comparison.value, comparison.peers) else {
                continue;
            };
            let Some(definition) = BENCHMARK_METRICS
                .iter()
                .find(|definition| definition.id == comparison.metric)
            else {
                continue;
            };
            let peer_median = r2(Some(peers.p50));
            let value = r2(Some(value));
            items.push(PackItem {
                id: format!("benchmark_{}", comparison.metric),
                label: format!(
                    "{} against {}+ peer apps (median {})",
                    definition.display_name,
                    projects.max(1),
                    peer_median.unwrap_or(peers.p50)
                ),
                unit: definition.unit,
                value,
                previous: peer_median,
                change_pct: change(value, peer_median),
                window: "trailing 12 months vs the peer median".to_owned(),
                lower_is_better: definition.better == Better::Lower,
                link: format!("{base}/benchmarks"),
                peer_median,
                standing: comparison
                    .standing
                    .map(|standing| standing.as_str().to_owned()),
            });
        }
    }

    let has_revenue = items
        .iter()
        .find(|item| item.id == "revenue")
        .is_some_and(|item| {
            item.value.unwrap_or(0.0) != 0.0 || item.previous.unwrap_or(0.0) != 0.0
        })
        || items
            .iter()
            .find(|item| item.id == "mrr")
            .is_some_and(|item| item.value.unwrap_or(0.0) > 0.0);
    Ok(InsightPack {
        project: project.name,
        computed_at: now.timestamp_millis(),
        currency: "USD",
        items,
        has_revenue,
    })
}

/// `insightInstructions`: the task part of the system prompt.
pub(crate) fn insight_instructions(project: &str) -> String {
    [
        format!("You are writing this week's growth insights for the project \"{project}\"."),
        "The user message holds a data pack FullRevenue computed from the project's own data: items with an id, a label, a value, the value it is compared with, the change in %, and the window.".to_owned(),
        format!("Pick the {MIN_INSIGHTS} to {MAX_INSIGHTS} most useful, concrete recommendations a founder or growth lead can act on this week."),
        "- Each finding quotes numbers from the pack (with their units) and says what changed or how the project compares. Never invent a number.".to_owned(),
        "- Each recommendation is one concrete action in FullRevenue or the app: for example an experiment on trial length or price, moving ad budget to a campaign with higher revenue per customer, a win-back campaign, Refund Control, a paywall change.".to_owned(),
        "- metric_ids lists the pack ids the insight rests on (at least one, from the pack only).".to_owned(),
        "- For benchmark_ items, `previous` is the peer median and `standing` says where the project is (top_quarter, above_median, below_median, bottom_quarter, already in the better direction); use it rather than comparing the numbers yourself. lower_is_better marks metrics such as churn and refunds.".to_owned(),
        "- Plain sentences only: no markdown, no links (the dashboard links each insight to its chart).".to_owned(),
        "- Prefer big changes, gaps to peer medians and campaign differences. If the data is thin, one insight may say what to collect first (for example attribution or more trial data).".to_owned(),
        "- You may call read tools (get-chart, get-attribution-report, get-benchmarks) to look closer; you cannot change anything.".to_owned(),
        "Answer with JSON only, no other text: {\"insights\":[{\"title\":\"at most 80 characters\",\"finding\":\"…\",\"recommendation\":\"…\",\"metric_ids\":[\"…\"]}}]".to_owned(),
    ]
    .join("\n")
}

/// The system prompt for one digest: the assistant's instructions, then the task.
pub(crate) fn system_prompt(
    project_id: &str,
    project_name: &str,
    user_name: Option<&str>,
    user_email: &str,
    role: &str,
    now: DateTime<Utc>,
) -> String {
    // The actor is read-only whatever the project allows.
    let scope = fr_assistant::assistant_scope(fr_assistant::AiAccess::ReadOnly, role);
    let context = PromptContext {
        project_id,
        project_name,
        user_name,
        user_email,
        role: scope.role,
        can_write: false,
        read_only_reason: scope.reason,
    };
    format!(
        "{}\n\n{}",
        instructions(&context, now),
        insight_instructions(project_name)
    )
}

/// The user message: the week and the pack, as the TypeScript formats it.
pub(crate) fn user_message(week: &str, pack: &InsightPack) -> String {
    format!(
        "Weekly growth insights for the week of {week}. Data pack:\n```json\n{}\n```",
        pack.prompt_json()
    )
}

/// The JSON in a model answer: a fenced ```json block, else the outermost braces.
pub(crate) fn extract_json(text: &str) -> Result<Value, String> {
    let fenced = regex::Regex::new(r"(?is)```(?:json)?\s*([\s\S]*?)```")
        .expect("the fenced-block regex compiles")
        .captures(text)
        .map(|captures| captures[1].to_owned());
    let braces = text
        .find('{')
        .zip(text.rfind('}'))
        .and_then(|(start, end)| text.get(start..=end))
        .map(str::to_owned);
    for candidate in [fenced, braces].into_iter().flatten() {
        if !candidate.trim_start().starts_with('{') {
            continue;
        }
        if let Ok(value) = serde_json::from_str(&candidate) {
            return Ok(value);
        }
    }
    let start: String = text
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(120)
        .collect();
    if start.is_empty() {
        Err("The model gave no answer.".to_owned())
    } else {
        Err(format!(
            "The answer has no JSON object (it began: \"{start}\")."
        ))
    }
}

/// One plain line: markdown links become their text, web addresses go, emphasis marks go,
/// whitespace collapses, and long text is cut.
fn one_line(text: &str, max: usize) -> String {
    let link = regex::Regex::new(r"\[([^\]]+)\]\([^)]*\)").expect("the link regex compiles");
    let url = regex::Regex::new(r#"(?i)\b(?:https?://|www\.)[^\s"'<>)]*"#)
        .expect("the url regex compiles");
    let spaces = regex::Regex::new(r"[ \t]{2,}").expect("the spaces regex compiles");
    let with_text = link.replace_all(text, "$1");
    let without_urls = url.replace_all(&with_text, "");
    let without_urls = spaces.replace_all(&without_urls, " ");
    let unmarked = without_urls
        .replace("**", "")
        .replace("__", "")
        .replace('`', "");
    let collapsed = unmarked.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.chars().count() > max {
        let head: String = collapsed.chars().take(max.saturating_sub(1)).collect();
        format!("{}…", head.trim_end())
    } else {
        collapsed
    }
}

fn text_field(value: &Value, key: &str, path: &str) -> Result<String, String> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(|text| text.trim().to_owned())
        .ok_or_else(|| format!("The JSON does not match the format: {path}.{key} is required"))
}

fn check_len(text: &str, min: usize, max: usize, path: &str, key: &str) -> Result<(), String> {
    let length = text.chars().count();
    if length < min || length > max {
        return Err(format!(
            "The JSON does not match the format: {path}.{key} must be between {min} and {max} characters"
        ));
    }
    Ok(())
}

/// Checks a model answer against the pack (`validateInsights`): 3 to 5 recommendations, each
/// citing pack ids, with the real numbers and links attached.
pub(crate) fn validate(text: &str, pack: &InsightPack) -> Result<Vec<Value>, String> {
    let parsed = extract_json(text)?;
    let insights = parsed
        .get("insights")
        .and_then(Value::as_array)
        .ok_or_else(|| "The JSON does not match the format: insights is required".to_owned())?;
    if insights.is_empty() || insights.len() > 10 {
        return Err(
            "The JSON does not match the format: insights must hold 1 to 10 recommendations"
                .to_owned(),
        );
    }
    let mut out: Vec<Value> = Vec::new();
    for (index, raw) in insights.iter().enumerate() {
        let path = format!("insights.{index}");
        let title = text_field(raw, "title", &path)?;
        check_len(&title, 3, 140, &path, "title")?;
        let finding = text_field(raw, "finding", &path)?;
        check_len(&finding, 10, 800, &path, "finding")?;
        let recommendation = text_field(raw, "recommendation", &path)?;
        check_len(&recommendation, 10, 800, &path, "recommendation")?;
        let metric_ids = raw
            .get("metric_ids")
            .and_then(Value::as_array)
            .ok_or_else(|| {
                format!("The JSON does not match the format: {path}.metric_ids is required")
            })?;
        if metric_ids.is_empty() || metric_ids.len() > 6 {
            return Err(format!(
                "The JSON does not match the format: {path}.metric_ids must hold 1 to 6 ids"
            ));
        }
        let mut ids: Vec<String> = Vec::new();
        for id in metric_ids {
            let id = id.as_str().ok_or_else(|| {
                format!("The JSON does not match the format: {path}.metric_ids must be strings")
            })?;
            if pack.item(id).is_some() && !ids.iter().any(|known| known == id) {
                ids.push(id.to_owned());
            }
        }
        if ids.is_empty() {
            continue;
        }
        let cited: Vec<&PackItem> = ids
            .iter()
            .map(|id| pack.item(id).expect("ids were checked"))
            .collect();
        let numbers: Vec<Value> = cited.iter().map(|item| item.number_json()).collect();
        let title = one_line(&title, 120);
        let finding = one_line(&finding, 700);
        let recommendation = one_line(&recommendation, 700);
        out.push(json!({
            "id": format!("ins_{}", index + 1),
            "title": title,
            "finding": finding,
            "recommendation": recommendation,
            "metric_ids": ids,
            "numbers": numbers,
            "link": cited[0].link,
            "ask": format!(
                "Tell me more about this growth insight and how to act on it: \"{}\". {}",
                one_line(&title, 120),
                one_line(&finding, 400)
            ),
        }));
        if out.len() == MAX_INSIGHTS {
            break;
        }
    }
    if out.len() < MIN_INSIGHTS {
        return Err(format!(
            "Only {} recommendations cite items of the data pack; {MIN_INSIGHTS} to {MAX_INSIGHTS} are needed, each with metric_ids from the pack.",
            out.len()
        ));
    }
    Ok(out)
}

/// One model call's text and token usage.
struct Answer {
    text: String,
    usage: fr_assistant::TokenUsage,
}

/// `stopWhen: isStepCount(6)`: model steps in one insights answer.
const INSIGHTS_STEPS: usize = 6;
/// From this step on the model must write the answer (`toolChoice: "none"`): no tool is offered.
const INSIGHTS_TOOL_STEPS: usize = 3;

/// `ask` with read tools: up to [`INSIGHTS_STEPS`] steps, tools offered for the first
/// [`INSIGHTS_TOOL_STEPS`]. The answer is the last step's text, unless the model wrote its JSON in
/// an earlier step next to a tool call.
async fn ask_with_tools(
    runtime: &fr_assistant::AssistantRuntime,
    system: &str,
    messages: Vec<ChatMessage>,
    tools: &[fr_assistant::tools::ToolSpec],
    executor: &std::sync::Arc<dyn fr_assistant::ExecutorHandle>,
) -> Result<Answer, String> {
    let mut conversation = messages;
    let mut texts: Vec<String> = Vec::new();
    let mut usage = fr_assistant::TokenUsage::ZERO;
    for step in 0..INSIGHTS_STEPS {
        let offered = if step < INSIGHTS_TOOL_STEPS {
            tools.to_vec()
        } else {
            Vec::new()
        };
        let request = ModelRequest {
            instructions: system.to_owned(),
            messages: conversation.clone(),
            tools: offered,
            max_output_tokens: INSIGHTS_MAX_OUTPUT_TOKENS,
        };
        let response = runtime
            .transport
            .send(&runtime.model, &request)
            .await
            .map_err(|error| error.user_message())?;
        let mut decoder = StreamDecoder::new(runtime.model.provider, "insights");
        let mut body = response.body;
        let mut text = String::new();
        let mut step_usage = fr_assistant::TokenUsage::ZERO;
        let mut failure: Option<String> = None;
        // Tool calls by the provider's index: id, name, arguments so far.
        let mut calls: std::collections::BTreeMap<usize, (String, String, String)> =
            std::collections::BTreeMap::new();
        let mut handle = |event: ProviderEvent| match event {
            ProviderEvent::TextDelta(delta) => text.push_str(&delta),
            ProviderEvent::ToolCallStart { index, id, name } => {
                calls.insert(index, (id, name, String::new()));
            }
            ProviderEvent::ToolCallDelta { index, delta } => {
                if let Some(call) = calls.get_mut(&index) {
                    call.2.push_str(&delta);
                }
            }
            ProviderEvent::Usage(step) => {
                // Anthropic reports usage twice; the larger value per direction is the step's.
                step_usage = fr_assistant::TokenUsage::new(
                    step_usage.input_tokens.max(step.input_tokens),
                    step_usage.output_tokens.max(step.output_tokens),
                );
            }
            ProviderEvent::Error(message) => failure = Some(message),
            _ => {}
        };
        while let Some(chunk) = body.next().await {
            let bytes = chunk.map_err(|error| error.user_message())?;
            for event in decoder.push(&bytes).map_err(|error| error.to_string())? {
                handle(event);
            }
        }
        for event in decoder.finish().map_err(|error| error.to_string())? {
            handle(event);
        }
        usage = fr_assistant::TokenUsage::new(
            usage.input_tokens + step_usage.input_tokens,
            usage.output_tokens + step_usage.output_tokens,
        );
        if let Some(message) = failure {
            return Err(message);
        }
        if !text.trim().is_empty() {
            texts.push(text.clone());
        }
        if calls.is_empty() {
            break;
        }
        let calls: Vec<fr_assistant::tools::ToolCall> = calls
            .into_values()
            .map(|(id, name, arguments)| {
                let input = serde_json::from_str(&arguments).unwrap_or_else(|_| json!({}));
                fr_assistant::tools::ToolCall::new(id, name, input)
            })
            .collect();
        conversation.push(ChatMessage::assistant_tool_calls(text, calls.clone()));
        for call in &calls {
            let offered = tools
                .iter()
                .any(|tool| tool.name == call.name && !tool.write);
            let result = if offered {
                executor.execute(call).await
            } else {
                Err(fr_assistant::tools::ToolError::new(format!(
                    "No tool named \"{}\" is available here.",
                    call.name
                )))
            };
            conversation.push(match result {
                Ok(output) => ChatMessage::tool_result(
                    call,
                    serde_json::to_string(&output).unwrap_or_else(|_| "null".to_owned()),
                ),
                Err(error) => ChatMessage::tool_error(call, error.message),
            });
        }
    }
    let text = texts
        .iter()
        .rev()
        .find(|text| text.contains('{'))
        .or(texts.last())
        .cloned()
        .unwrap_or_default();
    Ok(Answer { text, usage })
}

/// Asks the model once, with no tools, and reads its answer from the stream.
async fn ask(
    runtime: &fr_assistant::AssistantRuntime,
    system: &str,
    messages: Vec<ChatMessage>,
) -> Result<Answer, String> {
    let request = ModelRequest {
        instructions: system.to_owned(),
        messages,
        tools: Vec::new(),
        max_output_tokens: INSIGHTS_MAX_OUTPUT_TOKENS,
    };
    let response = runtime
        .transport
        .send(&runtime.model, &request)
        .await
        .map_err(|error| error.user_message())?;
    let mut decoder = StreamDecoder::new(runtime.model.provider, "insights");
    let mut body = response.body;
    let mut text = String::new();
    let mut usage = fr_assistant::TokenUsage::ZERO;
    let mut failure: Option<String> = None;
    while let Some(chunk) = body.next().await {
        let bytes = chunk.map_err(|error| error.user_message())?;
        let events = decoder.push(&bytes).map_err(|error| error.to_string())?;
        for event in events {
            match event {
                ProviderEvent::TextDelta(delta) => text.push_str(&delta),
                ProviderEvent::Usage(step) => {
                    // Anthropic reports usage twice; the larger value per direction is the step's.
                    usage = fr_assistant::TokenUsage::new(
                        usage.input_tokens.max(step.input_tokens),
                        usage.output_tokens.max(step.output_tokens),
                    );
                }
                ProviderEvent::Error(message) => failure = Some(message),
                _ => {}
            }
        }
    }
    for event in decoder.finish().map_err(|error| error.to_string())? {
        match event {
            ProviderEvent::TextDelta(delta) => text.push_str(&delta),
            ProviderEvent::Usage(step) => {
                usage = fr_assistant::TokenUsage::new(
                    usage.input_tokens.max(step.input_tokens),
                    usage.output_tokens.max(step.output_tokens),
                );
            }
            ProviderEvent::Error(message) => failure = Some(message),
            _ => {}
        }
    }
    if let Some(message) = failure {
        return Err(message);
    }
    Ok(Answer { text, usage })
}

/// Everything one generation needs that is fixed before it starts.
pub(crate) struct Generation<'a> {
    pub client: &'a Client,
    pub state: &'a AppState,
    pub project_id: &'a str,
    /// The signed-in person who pressed Refresh.
    pub user_id: &'a str,
    pub role: &'a str,
    pub now: DateTime<Utc>,
    pub runtime: &'a fr_assistant::AssistantRuntime,
}

/// `generateInsights`: generates (or regenerates) this week's digest and stores it.
pub(crate) async fn generate(generation: &Generation<'_>) -> Result<(), V2Error> {
    let client = generation.client;
    let project_id = generation.project_id;
    let user_id = generation.user_id;
    let now = generation.now;
    let runtime = generation.runtime;
    let project = fr_db::insights::project(client, project_id)
        .await?
        .ok_or_else(|| {
            V2Error::new(
                axum::http::StatusCode::BAD_REQUEST,
                "parameter_error",
                "Project not found.",
            )
        })?;
    if project.ai_access == "disabled" {
        return Err(V2Error::new(
            axum::http::StatusCode::FORBIDDEN,
            "authorization_error",
            "An admin turned FullRevenue AI off for this project.",
        ));
    }
    let actor = fr_db::assistant::user_profile(client, user_id)
        .await?
        .ok_or_else(|| {
            V2Error::new(
                axum::http::StatusCode::FORBIDDEN,
                "authorization_error",
                "The project has no admin to read its data as.",
            )
        })?;
    let caps = runtime.caps;
    let day = fr_assistant::caps::day_of(now);
    let usage = fr_db::assistant::usage_today(client, user_id, project_id, &day).await?;
    if usage.project.tokens >= caps.project_tokens_per_day {
        return Err(V2Error::new(
            axum::http::StatusCode::TOO_MANY_REQUESTS,
            "rate_limit_error",
            "This project has used today's FullRevenue AI allowance. It resets at midnight UTC.",
        ));
    }
    if usage.server.tokens >= caps.server_tokens_per_day {
        return Err(V2Error::new(
            axum::http::StatusCode::TOO_MANY_REQUESTS,
            "rate_limit_error",
            "FullRevenue AI is busy today. Try again tomorrow.",
        ));
    }
    let week = week_of(now);
    if !fr_db::insights::claim(client, project_id, &week, now).await? {
        return Err(V2Error::new(
            axum::http::StatusCode::CONFLICT,
            "resource_locked_error",
            "This week's insights are being written right now.",
        ));
    }

    let outcome = generate_claimed(generation, &project, &actor.0, &actor.1, &week).await;
    match outcome {
        Ok(()) => Ok(()),
        Err(error) => {
            let _ =
                fr_db::insights::save_error(client, project_id, &week, &error.message, now).await;
            Err(error)
        }
    }
}

async fn generate_claimed(
    generation: &Generation<'_>,
    project: &fr_db::insights::InsightProject,
    user_name: &Option<String>,
    user_email: &str,
    week: &str,
) -> Result<(), V2Error> {
    let Generation {
        client,
        state,
        project_id,
        user_id,
        role,
        now,
        runtime,
    } = *generation;
    let pack = build_pack(client, state, project_id, now).await?;
    let system = system_prompt(
        project_id,
        &project.name,
        user_name.as_deref(),
        user_email,
        role,
        now,
    );
    let messages = vec![ChatMessage::user(user_message(week, &pack))];
    // Read tools only, whatever the project allows and whoever asked.
    let tools: Vec<fr_assistant::tools::ToolSpec> = runtime
        .tools
        .iter()
        .filter(|tool| !tool.write)
        .cloned()
        .collect();
    let executor = super::assistant::executor_for(
        state,
        runtime,
        project_id,
        crate::v2::audit::AssistantActor {
            user_id: user_id.to_owned(),
            email: Some(user_email.to_owned()),
            conversation_id: format!("insights:{week}"),
        },
        now,
    );
    let answer = ask_with_tools(runtime, &system, messages.clone(), &tools, &executor)
        .await
        .map_err(|message| unprocessable(&message))?;
    record_usage(generation, answer.usage).await;
    let mut checked = validate(&answer.text, &pack);
    if let Err(reason) = &checked {
        // One repair attempt with the reason, so the model answers in text only.
        let mut repaired = messages;
        repaired.push(ChatMessage {
            role: ChatRole::Assistant,
            text: if answer.text.is_empty() {
                "(no answer)".to_owned()
            } else {
                answer.text.clone()
            },
            ..ChatMessage::default()
        });
        repaired.push(ChatMessage::user(format!(
            "That answer could not be used: {reason} Answer again with the JSON only."
        )));
        let answer = ask(runtime, &system, repaired)
            .await
            .map_err(|message| unprocessable(&message))?;
        record_usage(generation, answer.usage).await;
        checked = validate(&answer.text, &pack);
    }
    let insights = checked.map_err(|reason| unprocessable(&reason))?;
    fr_db::insights::save_ready(
        client,
        project_id,
        week,
        &Value::Array(insights),
        &pack.json(),
        &runtime.provider,
        &runtime.model.model,
        user_id,
        now,
    )
    .await?;
    Ok(())
}

fn unprocessable(message: &str) -> V2Error {
    V2Error::new(
        axum::http::StatusCode::BAD_GATEWAY,
        "server_error",
        format!(
            "The insights could not be written: {}",
            message.chars().take(300).collect::<String>()
        ),
    )
}

async fn record_usage(generation: &Generation<'_>, usage: fr_assistant::TokenUsage) {
    let Generation {
        client,
        project_id,
        user_id,
        now,
        ..
    } = *generation;
    if usage.total() == 0 {
        return;
    }
    let _ = fr_db::assistant::add_usage(
        client,
        user_id,
        project_id,
        &fr_assistant::caps::day_of(now),
        usage.input_tokens,
        usage.output_tokens,
    )
    .await;
}

// ---- The weekly digest email (`services/insights/digest.ts`) ----------------------------------

/// `DIGEST_HOUR`: the weekly digest starts at 06:00 UTC on Monday.
pub const DIGEST_HOUR: i64 = 6;

/// `digestOpen(now)`: whether this week's digest time (Monday [`DIGEST_HOUR`] UTC) has passed.
pub fn digest_open(now: DateTime<Utc>) -> bool {
    let week = week_of(now);
    let Some(monday) = chrono::NaiveDate::parse_from_str(&week, "%Y-%m-%d")
        .ok()
        .and_then(|date| date.and_hms_opt(0, 0, 0))
        .map(|at| at.and_utc())
    else {
        return false;
    };
    now >= monday + chrono::Duration::hours(DIGEST_HOUR)
}

/// What one digest tick did (`runInsightsDigest`'s return, so a test and a log can see it).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InsightsDigestReport {
    pub generated: u32,
    pub emailed: u32,
    pub failed: u32,
    pub project: Option<String>,
}

/// Why the digest tick could not run: no database, or the database failed.
#[derive(Debug)]
pub enum InsightsDigestError {
    /// The deployment has no `FULLREVENUE_DATABASE_URL`; the digest is off.
    NoDatabase,
    Connect(fr_db::ConnectError),
    Db(fr_db::models::QueryError),
}

impl std::fmt::Display for InsightsDigestError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoDatabase => f.write_str("no database URL configured"),
            Self::Connect(error) => error.fmt(f),
            Self::Db(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for InsightsDigestError {}

impl From<fr_db::ConnectError> for InsightsDigestError {
    fn from(error: fr_db::ConnectError) -> Self {
        Self::Connect(error)
    }
}

impl From<fr_db::models::QueryError> for InsightsDigestError {
    fn from(error: fr_db::models::QueryError) -> Self {
        Self::Db(error)
    }
}

/// `noUrls`: web addresses never reach an email (labels can hold campaign names).
fn no_urls(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut index = 0;
    while index < text.len() {
        let rest = &text[index..];
        let lower = rest.to_lowercase();
        if lower.starts_with("http://")
            || lower.starts_with("https://")
            || lower.starts_with("www.")
        {
            // `[^\s"'<>)]*`: the address runs to the next space, quote or bracket.
            let end = rest
                .find(|c: char| c.is_whitespace() || "\"'<>)".contains(c))
                .unwrap_or(rest.len());
            index += end.max(rest.chars().next().map_or(1, char::len_utf8));
            continue;
        }
        let c = rest.chars().next().expect("a character");
        out.push(c);
        index += c.len_utf8();
    }
    // `[ \t]{2,}` collapses to one space.
    let mut collapsed = String::with_capacity(out.len());
    let mut spaces = 0;
    for c in out.chars() {
        if c == ' ' || c == '\t' {
            spaces += 1;
            continue;
        }
        if spaces >= 2 {
            collapsed.push(' ');
        } else {
            for _ in 0..spaces {
                collapsed.push(' ');
            }
        }
        spaces = 0;
        collapsed.push(c);
    }
    if spaces >= 2 {
        collapsed.push(' ');
    } else {
        for _ in 0..spaces {
            collapsed.push(' ');
        }
    }
    collapsed
}

/// `1234` -> `1,234`: `toLocaleString("en-US")`'s grouping.
fn group_digits(digits: &str) -> String {
    let mut grouped = String::new();
    let mut rest = digits;
    while rest.len() > 3 {
        let split = rest.len() - 3;
        grouped.insert_str(0, &format!(",{}", &rest[split..]));
        rest = &rest[..split];
    }
    grouped.insert_str(0, rest);
    grouped
}

/// `toLocaleString("en-US")` for a number the pack rounded to two decimals.
fn js_number(value: f64) -> String {
    let rounded = (value * 1000.0).round() / 1000.0;
    if rounded.fract() == 0.0 {
        return group_digits(&format!("{:.0}", rounded.abs()));
    }
    let mut text = format!("{:.3}", rounded.abs());
    while text.ends_with('0') {
        text.pop();
    }
    let (whole, fraction) = text.split_once('.').unwrap_or((&text, ""));
    format!("{}.{}", group_digits(whole), fraction)
}

/// `fmtNumber`: `$`, `%` or a plain count, `n/a` for a missing value.
fn fmt_number(value: Option<f64>, unit: &str) -> String {
    let Some(value) = value else {
        return "n/a".to_owned();
    };
    match unit {
        "$" => {
            let decimals = if value.abs() < 100.0 { 2 } else { 0 };
            let rounded: f64 = if decimals == 2 {
                (value * 100.0).round() / 100.0
            } else {
                value.round()
            };
            let text = format!("{rounded:.decimals$}");
            match text.split_once('.') {
                Some((whole, fraction)) => format!("${}.{fraction}", group_digits(whole)),
                None => format!("${}", group_digits(&text)),
            }
        }
        "%" => format!("{value:.1}%"),
        _ => js_number(value),
    }
}

/// `numberLine`: "MRR $4,210 (−8.2% vs today vs 28 days ago)" for the email.
fn number_line(number: &Value) -> String {
    let raw_label = number.get("label").and_then(Value::as_str).unwrap_or("");
    // A trailing parenthetical ("(last 28 days)") is dropped; urls never reach the email.
    let label = match raw_label.strip_suffix(')') {
        Some(head) => match head.rfind(" (") {
            Some(at) => &raw_label[..at],
            None => raw_label,
        },
        None => raw_label,
    };
    let label = no_urls(label).trim().to_owned();
    let change = number.get("change_pct").and_then(Value::as_f64);
    let change = change
        .map(|change| {
            let sign = if change > 0.0 {
                "+"
            } else if change < 0.0 {
                "−"
            } else {
                ""
            };
            format!(" ({sign}{:.1}%)", change.abs())
        })
        .unwrap_or_default();
    let unit = number.get("unit").and_then(Value::as_str).unwrap_or("");
    let value = number.get("value").and_then(Value::as_f64);
    format!("{label} {}{change}", fmt_number(value, unit))
}

/// `weekLabel`: "September 1" for the Monday of the week.
fn week_label(week: &str) -> String {
    const MONTHS: [&str; 12] = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];
    match chrono::NaiveDate::parse_from_str(week, "%Y-%m-%d") {
        Ok(date) => format!(
            "{} {}",
            MONTHS[(date.month0() as usize).min(11)],
            date.day()
        ),
        Err(_) => week.to_owned(),
    }
}

/// `esc`, as the shared templates.
fn escape_html(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

/// One section of the digest: a title, its lines and the chart it rests on.
struct DigestBlock {
    title: String,
    lines: Vec<String>,
    link: String,
}

/// `insightsDigestEmail`: the week's ideas, one numbered block each, and the opt-out.
fn insights_digest_email(
    base: &str,
    project_name: &str,
    project_id: &str,
    week: &str,
    unsubscribe_url: Option<&str>,
    insights: &[Value],
) -> (String, String, String) {
    let label = week_label(week);
    let count = insights.len();
    let subject = format!("{project_name}: {count} growth ideas for the week of {label}");
    let preheader = insights
        .first()
        .and_then(|insight| insight.get("title"))
        .and_then(Value::as_str)
        .unwrap_or("This week's growth insights")
        .to_owned();
    let heading = format!("{count} growth ideas for {project_name}");
    let paragraphs = vec![format!(
        "FullRevenue AI read your charts for the week of {label} and picked what to act on. Every \
         number below comes from your own data."
    )];
    let blocks: Vec<DigestBlock> = insights
        .iter()
        .map(|insight| {
            let numbers: Vec<String> = insight
                .get("numbers")
                .and_then(Value::as_array)
                .map(|numbers| numbers.iter().map(number_line).collect())
                .unwrap_or_default();
            let mut lines = Vec::new();
            if !numbers.is_empty() {
                lines.push(numbers.join(" · "));
            }
            lines.push(
                insight
                    .get("finding")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
            );
            lines.push(format!(
                "What to do: {}",
                insight
                    .get("recommendation")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
            ));
            let link = insight
                .get("link")
                .and_then(Value::as_str)
                .unwrap_or_default();
            DigestBlock {
                title: insight
                    .get("title")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                lines,
                link: format!("{base}{link}"),
            }
        })
        .collect();
    let overview_url = format!("{base}/projects/{project_id}/overview");
    let after = vec![match unsubscribe_url {
        Some(url) => format!("Stop the weekly digest: {url}"),
        None => "Turn the weekly digest off in your notification settings.".to_owned(),
    }];
    let settings = format!("{base}/account/notifications");
    let reason = format!(
        "You received this because you are an admin of {project_name} and the weekly insights \
         digest is on."
    );

    let mut text = String::new();
    text.push_str(&heading);
    text.push_str("\n\n");
    for paragraph in &paragraphs {
        text.push_str(paragraph);
        text.push_str("\n\n");
    }
    for (index, block) in blocks.iter().enumerate() {
        text.push_str(&format!("{}. {}\n", index + 1, block.title));
        for line in &block.lines {
            text.push_str(line);
            text.push('\n');
        }
        text.push_str(&format!("Open the chart: {}\n\n", block.link));
    }
    text.push_str(&format!("Open the Overview: {overview_url}\n\n"));
    for line in &after {
        text.push_str(line);
        text.push_str("\n\n");
    }
    text.push_str("--\n");
    text.push_str(&reason);
    text.push_str("\nFullRevenue · Notification settings: ");
    text.push_str(&settings);

    let mut blocks_html = String::new();
    for (index, block) in blocks.iter().enumerate() {
        blocks_html.push_str(&format!(
            "<table role=\"presentation\" width=\"100%\" cellpadding=\"0\" cellspacing=\"0\" \
             border=\"0\" style=\"margin:0 0 20px;border-top:1px solid #E5E5E5;\">\
<tr><td style=\"padding:16px 0 0;\">\
<p style=\"margin:0 0 8px;font-size:15px;line-height:22px;font-weight:600;color:#0A0A0A;\">\
<span style=\"color:#737373;\">{number}.</span> {title}</p>{lines}\
<p style=\"margin:0;font-size:13px;line-height:20px;\"><a href=\"{link}\" \
style=\"color:#0A0A0A;font-weight:600;\">Open the chart →</a></p>\
</td></tr></table>",
            number = index + 1,
            title = escape_html(&block.title),
            lines = block
                .lines
                .iter()
                .map(|line| format!(
                    "<p style=\"margin:0 0 8px;font-size:14px;line-height:22px;color:#525252;\">{}</p>",
                    escape_html(line)
                ))
                .collect::<String>(),
            link = escape_html(&block.link),
        ));
    }
    let after_html = after
        .iter()
        .map(|line| {
            format!(
                "<p style=\"margin:0 0 12px;font-size:13px;line-height:20px;color:#525252;\">{}</p>",
                escape_html(line)
            )
        })
        .collect::<String>();
    let html = format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><title>{title}</title>\
</head><body style=\"margin:0;padding:0;background:#FFFFFF;font-family:Manrope,-apple-system,\
BlinkMacSystemFont,'Segoe UI',Roboto,Helvetica,Arial,sans-serif;color:#0A0A0A;\">\
<div style=\"display:none;max-height:0;overflow:hidden;opacity:0;\">{preheader}</div>\
<table role=\"presentation\" width=\"100%\" cellpadding=\"0\" cellspacing=\"0\" border=\"0\">\
<tr><td align=\"center\" style=\"padding:32px 16px;\"><table role=\"presentation\" width=\"600\" \
cellpadding=\"0\" cellspacing=\"0\" border=\"0\" style=\"max-width:600px;\"><tr><td>\
<h1 style=\"margin:0 0 16px;font-size:22px;line-height:30px;font-weight:600;color:#0A0A0A;\">{heading}</h1>\
{paragraphs}{blocks}\
<p style=\"margin:8px 0 24px;\"><a href=\"{overview}\" style=\"display:inline-block;padding:12px 20px;\
background:#0A0A0A;color:#FFFFFF;font-size:13px;font-weight:600;text-decoration:none;\">\
Open the Overview</a></p>{after}\
</td></tr><tr><td style=\"border-top:1px solid #E5E5E5;padding:20px 0 0;font-size:12px;line-height:18px;color:#737373;\">\
{reason}<br>FullRevenue · <a href=\"{settings}\" style=\"color:#737373;\">Notification settings</a>\
</td></tr></table></td></tr></table></body></html>",
        title = escape_html(&subject),
        preheader = escape_html(&preheader),
        heading = escape_html(&heading),
        paragraphs = paragraphs
            .iter()
            .map(|paragraph| format!(
                "<p style=\"margin:0 0 16px;font-size:15px;line-height:24px;color:#0A0A0A;\">{}</p>",
                escape_html(paragraph)
            ))
            .collect::<String>(),
        blocks = blocks_html,
        overview = escape_html(&overview_url),
        after = after_html,
        reason = escape_html(&reason),
        settings = escape_html(&settings),
    );
    (subject, text, html)
}

/// `emailDigest`: emails a project's ready insights for this week to its admins with the digest
/// on, once. Returns how many were sent.
async fn email_digest(
    client: &fr_db::Client,
    state: &AppState,
    now: DateTime<Utc>,
    project_id: &str,
    week: &str,
) -> Result<usize, fr_db::models::QueryError> {
    let Some(row) = fr_db::insights::ready_digest(client, project_id, week).await? else {
        return Ok(0);
    };
    if row.status != "ready" || row.emailed_at.is_some() {
        return Ok(0);
    }
    // Claim the send first, so two ticks never email twice.
    if !fr_db::insights::claim_email(client, project_id, week, now).await? {
        return Ok(0);
    }
    let name = fr_db::insights::project(client, project_id)
        .await?
        .map(|project| project.name)
        .unwrap_or_else(|| "your project".to_owned());
    let admins = fr_db::insights::digest_admins(client, project_id).await?;
    let base = base_url(state.public_url());
    let insights = row.insights.as_array().cloned().unwrap_or_else(Vec::new);
    let Some(mailer) = state.mailer() else {
        return Ok(0);
    };
    let mut sent = 0;
    for (user_id, email) in admins {
        let token = crate::insights_public::digest_token(&user_id, state.digest_key());
        let unsubscribe_url = token.map(|token| {
            format!(
                "{base}/auth/insights/unsubscribe?token={}",
                urlencode(&token)
            )
        });
        let (subject, text, html) = insights_digest_email(
            &base,
            &name,
            project_id,
            week,
            unsubscribe_url.as_deref(),
            &insights,
        );
        let headers = match unsubscribe_url.as_deref() {
            Some(url) if url.starts_with("https://") => vec![
                ("List-Unsubscribe".to_owned(), format!("<{url}>")),
                (
                    "List-Unsubscribe-Post".to_owned(),
                    "List-Unsubscribe=One-Click".to_owned(),
                ),
            ],
            _ => Vec::new(),
        };
        let mail = OutgoingMail {
            to: email.clone(),
            subject,
            text,
            html,
            reply_to: None,
            headers,
            from_name: None,
            from: None,
        };
        if matches!(mailer.send(mail).await, Ok(true)) {
            sent += 1;
        }
    }
    Ok(sent)
}

/// `encodeURIComponent` for a token: everything but the unreserved set.
fn urlencode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z'
            | b'a'..=b'z'
            | b'0'..=b'9'
            | b'-'
            | b'_'
            | b'.'
            | b'!'
            | b'~'
            | b'*'
            | b'\''
            | b'('
            | b')' => out.push(byte as char),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// `deps.publicUrl`, trimmed of trailing slashes, defaulting to the hosted dashboard.
fn base_url(public_url: Option<&str>) -> String {
    public_url
        .unwrap_or("https://up.vocostar.com")
        .trim_end_matches('/')
        .to_owned()
}

/// `runInsightsDigest`: one step of the weekly digest, once past Monday [`DIGEST_HOUR`] UTC —
/// first a ready digest this week's Refresh wrote but never emailed, else one project due its
/// week (generated as its owner, then emailed). Only runs where the digest is on
/// (`state.insights_digest_enabled()`) and a model is configured.
pub async fn run_insights_digest(
    state: &AppState,
    database_url: Option<&str>,
    now: DateTime<Utc>,
    force: bool,
) -> Result<InsightsDigestReport, InsightsDigestError> {
    let mut out = InsightsDigestReport::default();
    if !state.insights_digest_enabled() {
        return Ok(out);
    }
    let Some(runtime) = state.assistant_runtime() else {
        return Ok(out);
    };
    if !force && !digest_open(now) {
        return Ok(out);
    }
    let database_url = database_url.ok_or(InsightsDigestError::NoDatabase)?;
    let client = fr_db::connect(database_url).await?;
    let week = week_of(now);
    // First: insights written this week (by Refresh) that were never emailed.
    if let Some(project_id) = fr_db::insights::pending_digest_project(&client, &week).await? {
        out.project = Some(project_id.clone());
        out.emailed = email_digest(&client, state, now, &project_id, &week).await? as u32;
        return Ok(out);
    }
    // Then a project due its week: production revenue in the last 90 days, nothing written yet.
    let Some(project_id) =
        fr_db::insights::due_digest_project(&client, &week, now - chrono::Duration::days(90))
            .await?
    else {
        return Ok(out);
    };
    out.project = Some(project_id.clone());
    let Some(actor) = fr_db::insights::digest_actor(&client, &project_id).await? else {
        // No admin to read the data as: record it so the next tick moves on, as the TypeScript.
        let _ = fr_db::insights::record_scheduled_error(
            &client,
            &project_id,
            &week,
            "The project has no admin to read its data as.",
            now,
        )
        .await;
        out.failed = 1;
        return Ok(out);
    };
    let generation = Generation {
        client: &client,
        state,
        project_id: &project_id,
        user_id: &actor.user_id,
        role: &actor.role,
        now,
        runtime,
    };
    match generate(&generation).await {
        Ok(()) => {
            out.generated = 1;
            out.emailed = email_digest(&client, state, now, &project_id, &week).await? as u32;
        }
        Err(error) => {
            // The server's daily AI allowance is used up: every project would be refused, so none
            // is marked; the digest continues with this project tomorrow.
            if error.message.starts_with("FullRevenue AI is busy today") {
                return Ok(out);
            }
            out.failed = 1;
            if error.status != axum::http::StatusCode::CONFLICT {
                eprintln!("insights digest: project {project_id}: {}", error.message);
            }
            // A refusal before generation started leaves no row: record one so the next tick
            // moves on (an existing row, running or written, is left alone).
            let _ = fr_db::insights::record_scheduled_error(
                &client,
                &project_id,
                &week,
                &error.message,
                now,
            )
            .await;
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: &str, value: f64) -> PackItem {
        PackItem {
            id: id.to_owned(),
            label: id.to_owned(),
            unit: "$",
            value: Some(value),
            previous: Some(value / 2.0),
            change_pct: Some(100.0),
            window: "last 28 days".to_owned(),
            lower_is_better: false,
            link: format!("/projects/p/charts/{id}"),
            peer_median: None,
            standing: None,
        }
    }

    fn pack() -> InsightPack {
        InsightPack {
            project: "Scanner".to_owned(),
            computed_at: 0,
            currency: "USD",
            items: vec![
                item("mrr", 29.98),
                item("revenue", 10.0),
                item("churn", 0.0),
            ],
            has_revenue: true,
        }
    }

    #[test]
    fn week_of_is_the_monday_of_the_utc_week() {
        for (day, monday) in [
            ("2026-09-07T00:00:00Z", "2026-09-07"),
            ("2026-09-10T23:59:59Z", "2026-09-07"),
            ("2026-09-13T12:00:00Z", "2026-09-07"),
            ("2026-09-14T00:00:00Z", "2026-09-14"),
        ] {
            let now = DateTime::parse_from_rfc3339(day)
                .unwrap()
                .with_timezone(&Utc);
            assert_eq!(week_of(now), monday, "{day}");
        }
    }

    #[test]
    fn a_fenced_answer_is_checked_and_the_real_numbers_are_attached() {
        let text = "Here you go:\n```json\n{\"insights\":[\
            {\"title\":\"MRR is up\",\"finding\":\"MRR is 29.98 dollars this month.\",\
             \"recommendation\":\"Test an annual plan.\",\"metric_ids\":[\"mrr\",\"unknown\"]},\
            {\"title\":\"Revenue grew\",\"finding\":\"Revenue is 10 dollars over 28 days.\",\
             \"recommendation\":\"Move budget to the best campaign.\",\"metric_ids\":[\"revenue\"]},\
            {\"title\":\"Churn is zero\",\"finding\":\"No subscription churned in 28 days.\",\
             \"recommendation\":\"Watch the next cohort.\",\"metric_ids\":[\"churn\"]}]}\n```";
        let insights = validate(text, &pack()).expect("the answer is usable");
        assert_eq!(insights.len(), 3);
        assert_eq!(insights[0]["id"], "ins_1");
        assert_eq!(insights[0]["metric_ids"], json!(["mrr"]));
        assert_eq!(insights[0]["numbers"][0]["value"], json!(29.98));
        assert_eq!(insights[0]["link"], "/projects/p/charts/mrr");
        assert_eq!(
            insights[0]["ask"],
            "Tell me more about this growth insight and how to act on it: \"MRR is up\". MRR is 29.98 dollars this month."
        );
    }

    #[test]
    fn fewer_than_three_cited_insights_are_refused() {
        let text = "{\"insights\":[{\"title\":\"One\",\"finding\":\"A finding here.\",\
                    \"recommendation\":\"Do something.\",\"metric_ids\":[\"nope\"]}]}";
        let error = validate(text, &pack()).expect_err("no usable insight");
        assert!(error.starts_with("Only 0 recommendations"), "{error}");
    }

    #[test]
    fn an_answer_without_json_says_how_it_began() {
        let error = extract_json("I could not do that.").expect_err("no json");
        assert_eq!(
            error,
            "The answer has no JSON object (it began: \"I could not do that.\")."
        );
        assert_eq!(
            extract_json("   ").unwrap_err(),
            "The model gave no answer."
        );
    }

    #[test]
    fn one_line_removes_links_urls_and_emphasis() {
        assert_eq!(
            one_line(
                "See [the chart](https://x.test/a) and **www.bad.test** now",
                120
            ),
            "See the chart and now"
        );
    }

    #[test]
    fn digest_numbers_use_the_typescripts_formatting() {
        assert_eq!(fmt_number(Some(4210.0), "$"), "$4,210");
        assert_eq!(fmt_number(Some(42.5), "$"), "$42.50");
        assert_eq!(fmt_number(Some(3.1), "%"), "3.1%");
        assert_eq!(fmt_number(Some(1234.0), "#"), "1,234");
        assert_eq!(fmt_number(Some(1234.5), "#"), "1,234.5");
        assert_eq!(fmt_number(None, "$"), "n/a");
    }

    #[test]
    fn a_digest_number_line_drops_a_trailing_parenthesis_and_urls() {
        // A trailing "(last 28 days)" is dropped; a parenthesis in the middle stays, and a label
        // that looks like an address never reaches the email.
        assert_eq!(
            number_line(&json!({
                "label": "MRR (last 28 days)", "unit": "$", "value": 4210, "change_pct": 5.25
            })),
            "MRR $4,210 (+5.2%)"
        );
        assert_eq!(
            number_line(&json!({
                "label": "Revenue per user (USD)", "unit": "$", "value": 12.5, "change_pct": null
            })),
            "Revenue per user $12.50"
        );
        assert_eq!(
            number_line(&json!({
                "label": "Revenue per user (USD) now", "unit": "$", "value": 12.5,
                "change_pct": null
            })),
            "Revenue per user (USD) now $12.50"
        );
        assert_eq!(
            number_line(&json!({
                "label": "Churn www.bad.test", "unit": "%", "value": 3.1, "change_pct": -22.5
            })),
            "Churn 3.1% (−22.5%)"
        );
    }

    #[test]
    fn the_digest_opens_on_monday_at_six_utc() {
        let at = |text: &str| {
            DateTime::parse_from_rfc3339(text)
                .unwrap()
                .with_timezone(&Utc)
        };
        assert_eq!(week_of(at("2026-08-31T07:00:00Z")), "2026-08-31");
        assert!(!digest_open(at("2026-08-31T05:59:59Z")));
        assert!(digest_open(at("2026-08-31T06:00:00Z")));
        // Sunday is the week before: its Monday already opened.
        assert!(digest_open(at("2026-09-06T23:00:00Z")));
        assert!(!digest_open(at("2026-09-07T05:00:00Z")), "the new week");
    }
}
