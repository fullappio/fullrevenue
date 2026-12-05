//! Benchmarks (FullRevenue Cloud only): the project's values against peer percentiles.
//!
//! Sources, ported literally:
//! - `apps/server/src/routes/v2/benchmarks.ts` (routes, admin rule, bodies);
//! - `apps/server/src/services/benchmarks.ts` (`benchmarksFor`, `settingsOf`, `setBenchmarkSharing`,
//!   `computeProjectBenchmarks`, `rebuildAggregates`, `pruneBenchmarkValues`, `runBenchmarkJob`);
//! - `packages/core/src/benchmarks.ts` through [`fr_charts::benchmarks`].
//!
//! On a self-hosted server `deps.benchmarks` is off: `GET …/benchmarks` answers
//! `available: false`, the settings read still answers, and setting them is the TypeScript's 404.
//! Cloud computes a project's own slices synchronously when sharing is turned on (the TypeScript
//! starts the same computation in the background and the page polls; the stored end state and the
//! response are identical).
//!
//! The nightly job is [`run_benchmark_job`]: from 02:00 UTC it computes the values of sharing
//! projects not yet done today (one project per call unless [`JobOptions::max_projects`] says
//! otherwise), then rebuilds today's k-anonymous aggregates once every project is done. The Worker
//! cron and the Node tick call [`run_benchmark_tick`], which opens one connection and runs one step.

use axum::Json;
use axum::Router;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use chrono::{DateTime, NaiveDate, Timelike, Utc};
use fr_charts::benchmarks::{
    ALL, BENCHMARK_CATEGORIES, BENCHMARK_METRICS, BenchmarkMetricDef, BenchmarkOptions,
    K_ANONYMITY, MetricValues, Standing, benchmark_window, compare_to_peers, is_category,
    project_benchmark_slices,
};
use fr_db::benchmarks as bench_db;
use fr_db::charts::{ChartLoadOptions, ChartSources};
use fr_db::js::number as jsnum;
use serde_json::{Map, Value, json};

use crate::AppState;
use crate::v2::{
    self, Principal, V2Error, authorize, database, first, read_json, request_now, zod_issue,
};

/// `START_HOUR`: the nightly job starts at 02:00 UTC.
const START_HOUR: u32 = 2;

pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/v2/projects/{project_id}/benchmarks", get(benchmarks))
        .route(
            "/v2/projects/{project_id}/benchmarks/settings",
            get(settings_get).post(settings_post),
        )
}

// ---- Handlers -------------------------------------------------------------------------------

async fn benchmarks(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
) -> Response {
    match benchmarks_answer(&state, &project_id, &headers, &query).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn benchmarks_answer(
    state: &AppState,
    project_id: &str,
    headers: &HeaderMap,
    query: &[(String, String)],
) -> Result<Value, V2Error> {
    let now = request_now(state);
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "charts_metrics:charts:read",
    )
    .await?;
    if !state.benchmarks_enabled() {
        drop(client);
        return Ok(json!({
            "object": "benchmarks",
            "available": false,
            "reason": "Benchmarks are a FullRevenue Cloud feature. A self-hosted server shares nothing.",
        }));
    }
    let read = |key: &str| first(query, key).filter(|value| !value.is_empty());
    let category = read("category");
    let platform = read("platform");
    let country = read("country").map(str::to_uppercase);
    let body = benchmarks_for(
        &client,
        state,
        project_id,
        BenchmarksQuery {
            category,
            platform,
            country: country.as_deref(),
        },
        now,
    )
    .await?;
    drop(client);
    Ok(body)
}

struct BenchmarksQuery<'a> {
    category: Option<&'a str>,
    platform: Option<&'a str>,
    country: Option<&'a str>,
}

/// `benchmarksFor`: everything the Benchmarks page shows one project.
async fn benchmarks_for(
    client: &fr_db::Client,
    state: &AppState,
    project_id: &str,
    query: BenchmarksQuery<'_>,
    now: DateTime<Utc>,
) -> Result<Value, V2Error> {
    let options = state.benchmark_options();
    let k = options
        .and_then(|options| options.k)
        .unwrap_or(K_ANONYMITY)
        .max(2);
    let settings = bench_db::project_settings(client, project_id).await?;
    let settings_json = json!({
        "share": settings.share,
        "category": settings.category,
        "shared_at": settings.shared_at.map(|at| at.timestamp_millis()),
    });
    let last_run = bench_db::last_aggregated_run(client).await?;
    let (window_from, window_to) = benchmark_window(now.timestamp_millis());
    let mut base = Map::new();
    base.insert("object".to_owned(), json!("benchmarks"));
    base.insert("available".to_owned(), json!(true));
    base.insert("settings".to_owned(), settings_json);
    base.insert(
        "last_computed_at".to_owned(),
        last_run
            .as_ref()
            .and_then(|run| run.aggregated_at)
            .map(|at| json!(at.timestamp_millis()))
            .unwrap_or(Value::Null),
    );
    base.insert("next_run_at".to_owned(), json!(next_run_at(now)));
    base.insert("k_anonymity".to_owned(), json!(k));
    base.insert(
        "window".to_owned(),
        json!({
            "start_date": fr_charts::time::iso_day(window_from),
            "end_date": fr_charts::time::iso_day(window_to - 86_400_000),
        }),
    );
    base.insert("categories".to_owned(), categories_json());
    base.insert("metrics_catalog".to_owned(), catalog_json());
    if !settings.share {
        base.insert("peer_group".to_owned(), Value::Null);
        base.insert("own_computed_at".to_owned(), Value::Null);
        base.insert("metrics".to_owned(), json!([]));
        base.insert("opportunity".to_owned(), Value::Null);
        base.insert("options".to_owned(), Value::Null);
        return Ok(Value::Object(base));
    }

    let category = match query.category {
        Some(value) if value == ALL || is_category(Some(value)) => value.to_owned(),
        _ => settings.category.clone().unwrap_or_else(|| ALL.to_owned()),
    };
    let platform = match query.platform {
        Some("ios") => "ios",
        Some("android") => "android",
        _ => ALL,
    };
    let country = match query.country {
        Some(value) if value.len() == 2 && value.chars().all(|c| c.is_ascii_uppercase()) => value,
        _ => ALL,
    };
    let own = bench_db::project_values(client, project_id, platform, country).await?;
    let groups = bench_db::aggregates(client, &category, platform, country).await?;
    let by_metric = bench_db::aggregates_by_metric(&groups);
    let own_metrics: Option<MetricValues> = own
        .as_ref()
        .map(|own| bench_db::parse_metric_values(&own.metrics));
    let (rows, opportunity) = compare_to_peers(own_metrics.as_ref(), &by_metric, Some(k));
    let projects = groups
        .iter()
        .filter(|group| group.projects >= k)
        .map(|group| group.projects)
        .max()
        .unwrap_or(0);
    let published = bench_db::published_slices(client, &category, k).await?;
    let mine = bench_db::project_slices(client, project_id).await?;
    let mut countries: Vec<String> = Vec::new();
    for (_, value) in published.iter().chain(mine.iter()) {
        if value != ALL && !countries.contains(value) {
            countries.push(value.clone());
        }
    }
    countries.sort();
    let metrics: Vec<Value> = rows
        .iter()
        .map(|row| {
            let definition = row.definition();
            json!({
                "metric": row.metric,
                "value": row.value.map(jsnum).unwrap_or(Value::Null),
                "sample": row.sample,
                "peers": row.peers.as_ref().map(peers_json).unwrap_or(Value::Null),
                "percentile": row.percentile,
                "standing": row.standing.map(Standing::as_str),
                "definition": definition_json(definition),
            })
        })
        .collect();
    base.insert(
        "peer_group".to_owned(),
        json!({
            "category": category,
            "platform": platform,
            "country": country,
            "projects": if projects > 0 { json!(projects) } else { Value::Null },
        }),
    );
    base.insert(
        "own_computed_at".to_owned(),
        own.as_ref()
            .map(|own| json!(own.computed_at.timestamp_millis()))
            .unwrap_or(Value::Null),
    );
    base.insert("metrics".to_owned(), Value::Array(metrics));
    base.insert(
        "opportunity".to_owned(),
        opportunity.map(Value::String).unwrap_or(Value::Null),
    );
    base.insert(
        "options".to_owned(),
        json!({
            "countries": countries,
            "platforms": [ALL, "ios", "android"],
        }),
    );
    Ok(Value::Object(base))
}

fn peers_json(peers: &fr_charts::benchmarks::PeerPercentiles) -> Value {
    json!({
        "projects": peers.projects,
        "p10": peers.p10.map(jsnum).unwrap_or(Value::Null),
        "p25": jsnum(peers.p25),
        "p50": jsnum(peers.p50),
        "p75": jsnum(peers.p75),
        "p90": peers.p90.map(jsnum).unwrap_or(Value::Null),
    })
}

fn catalog_json() -> Value {
    Value::Array(BENCHMARK_METRICS.iter().map(definition_json).collect())
}

fn categories_json() -> Value {
    Value::Array(
        BENCHMARK_CATEGORIES
            .iter()
            .map(|(id, display_name)| json!({"id": id, "display_name": display_name}))
            .collect(),
    )
}

fn definition_json(metric: &BenchmarkMetricDef) -> Value {
    let chart = match metric.chart {
        Some(chart) => {
            let mut value = Map::new();
            value.insert("name".to_owned(), json!(chart.name));
            if !chart.selectors.is_empty() {
                value.insert(
                    "selectors".to_owned(),
                    Value::Object(
                        chart
                            .selectors
                            .iter()
                            .map(|(key, value)| ((*key).to_owned(), json!(value)))
                            .collect(),
                    ),
                );
            }
            Value::Object(value)
        }
        None => Value::Null,
    };
    json!({
        "id": metric.id,
        "display_name": metric.display_name,
        "description": metric.description,
        "unit": metric.unit,
        "better": metric.better.as_str(),
        "min_sample": metric.min_sample,
        "sample_label": metric.sample_label,
        "chart": chart,
    })
}

/// `nextRunAt`: today at 02:00 UTC, or tomorrow when that has passed.
fn next_run_at(now: DateTime<Utc>) -> i64 {
    let date: NaiveDate = now.date_naive();
    let today = date
        .and_hms_opt(START_HOUR, 0, 0)
        .map(|date| date.and_utc().timestamp_millis())
        .unwrap_or_else(|| now.timestamp_millis());
    if today > now.timestamp_millis() {
        today
    } else {
        today + 86_400_000
    }
}

// ---- The nightly job ------------------------------------------------------------------------

/// What one call of the nightly job did (`runBenchmarkJob`'s answer).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BenchmarkJobReport {
    /// Projects whose slices were computed in this call.
    pub computed: usize,
    /// Whether this call rebuilt the aggregates.
    pub aggregated: bool,
    /// How many peer groups the rebuild published.
    pub groups: usize,
}

/// `runBenchmarkJob`'s `d.benchmarks` and `BenchmarkOptions & { budgetMs, force }`.
#[derive(Debug, Clone, Default)]
pub struct JobOptions {
    /// `deps.benchmarks`: false on a self-hosted server, where the job does nothing.
    pub enabled: bool,
    /// `force`: run before 02:00 UTC (tests).
    pub force: bool,
    /// How many projects one call computes. The TypeScript bounds a call by 20 seconds; a Rust call
    /// is bounded by a count instead (the cron calls it every minute), so the Worker's budget is a
    /// deterministic one project per step.
    pub max_projects: Option<usize>,
    /// `deps.benchmarkOptions`: a lower k and smaller minimum samples (tests, the e2e server).
    pub benchmark: Option<BenchmarkOptions>,
}

/// The job's step budget when the caller names none (`runBenchmarkJob` without `budgetMs` computes
/// as much as fits in 20 s; the port does one project per call).
pub const DEFAULT_MAX_PROJECTS: usize = 1;

/// `computeProjectBenchmarks`: recompute one project's slices and replace its stored values. Returns
/// how many slices were stored.
async fn compute_project_benchmarks(
    client: &mut fr_db::Client,
    project_id: &str,
    category: &str,
    now: DateTime<Utc>,
    min_sample: &std::collections::HashMap<String, i64>,
) -> Result<usize, fr_db::models::QueryError> {
    let (from, to) = fr_charts::benchmarks::window_days(now.timestamp_millis());
    let input = fr_db::charts::load(
        client,
        &ChartLoadOptions {
            project_id: project_id.to_owned(),
            sandbox: false,
            now,
            currency: "USD".to_owned(),
            as_of: None,
            sources: ChartSources {
                // Ad revenue counts in ARPU; activity days give active customers.
                sdk_types: vec!["rc_ads_ad_revenue".to_owned()],
                activity: Some((from, to)),
                refund_requests: false,
                attribute_keys: Vec::new(),
            },
        },
    )
    .await?;
    let slices = project_benchmark_slices(&input, min_sample);
    let day = fr_charts::time::iso_day(now.timestamp_millis());
    let stored =
        fr_db::benchmarks::replace_project_values(client, project_id, category, &day, now, &slices)
            .await?;
    Ok(if stored { slices.len() } else { 0 })
}

/// `runBenchmarkJob`, one step per call: compute the sharing projects not yet done today (at most
/// [`JobOptions::max_projects`]), then rebuild today's aggregates once all of them are done.
///
/// A project's computation is marked attempted before it runs, so a step cut off by a CPU limit
/// counts the project as done today with no values instead of retrying it forever, exactly like the
/// TypeScript. One project's failure never stops the night.
pub async fn run_benchmark_job(
    client: &mut fr_db::Client,
    now: DateTime<Utc>,
    options: &JobOptions,
) -> Result<BenchmarkJobReport, fr_db::models::QueryError> {
    let mut out = BenchmarkJobReport::default();
    if !options.enabled {
        return Ok(out);
    }
    if !options.force && now.time().hour() < START_HOUR {
        return Ok(out);
    }
    let day = fr_charts::time::iso_day(now.timestamp_millis());
    let k = options.benchmark.as_ref().and_then(|benchmark| benchmark.k);
    let k_deciles = options
        .benchmark
        .as_ref()
        .and_then(|benchmark| benchmark.k_deciles);
    let min_sample = options
        .benchmark
        .as_ref()
        .map(|benchmark| benchmark.min_sample.clone())
        .unwrap_or_default();
    let max_projects = options.max_projects.unwrap_or(DEFAULT_MAX_PROJECTS).max(1);
    fr_db::benchmarks::start_run(client, &day, now).await?;
    loop {
        // Sharing projects without values computed today, oldest first.
        let Some(due) = fr_db::benchmarks::next_due_project(client, &day).await? else {
            break;
        };
        if out.computed >= max_projects {
            return Ok(out);
        }
        // Marked attempted today first: a computation cut off by the Worker's CPU limit moves the
        // next tick on to the next project instead of retrying this one forever.
        fr_db::benchmarks::mark_project_attempted(client, &due.id, &due.category, &day, now)
            .await?;
        // One project's failure must not stop the night: it keeps the empty row written above.
        let _ = compute_project_benchmarks(client, &due.id, &due.category, now, &min_sample).await;
        out.computed += 1;
    }
    let run = fr_db::benchmarks::run_state(client, &day).await?;
    if run.is_some_and(|run| run.aggregated_at.is_none()) {
        fr_db::benchmarks::prune_values(client).await?;
        out.groups = fr_db::benchmarks::rebuild_aggregates(client, now, k, k_deciles).await?;
        fr_db::benchmarks::finish_run(client, &day, now, out.groups).await?;
        out.aggregated = true;
    }
    Ok(out)
}

/// The scheduler's entry (`runBenchmarkJob` from the cron): open one connection, run one step.
pub async fn run_benchmark_tick(
    database_url: Option<&str>,
    now: DateTime<Utc>,
    options: &JobOptions,
) -> Result<BenchmarkJobReport, BenchmarkTickError> {
    let database_url = database_url.ok_or(BenchmarkTickError::NoDatabase)?;
    let mut client = fr_db::connect(database_url)
        .await
        .map_err(BenchmarkTickError::Connect)?;
    let report = run_benchmark_job(&mut client, now, options)
        .await
        .map_err(BenchmarkTickError::Query)?;
    drop(client);
    Ok(report)
}

/// Why a benchmark tick could not run.
#[derive(Debug)]
pub enum BenchmarkTickError {
    NoDatabase,
    Connect(fr_db::ConnectError),
    Query(fr_db::models::QueryError),
}

impl std::fmt::Display for BenchmarkTickError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoDatabase => formatter
                .write_str("no database URL configured (FULLREVENUE_DATABASE_URL or DATABASE_URL)"),
            Self::Connect(error) => write!(formatter, "{error}"),
            Self::Query(error) => write!(formatter, "{error}"),
        }
    }
}

impl std::error::Error for BenchmarkTickError {}

// ---- Settings -------------------------------------------------------------------------------

async fn settings_get(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
) -> Response {
    match settings_get_answer(&state, &project_id, &headers).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn settings_get_answer(
    state: &AppState,
    project_id: &str,
    headers: &HeaderMap,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "project_configuration:projects:read",
    )
    .await?;
    let body = settings_of(&client, state, project_id).await?;
    drop(client);
    Ok(body)
}

async fn settings_of(
    client: &fr_db::Client,
    state: &AppState,
    project_id: &str,
) -> Result<Value, V2Error> {
    let settings = bench_db::project_settings(client, project_id).await?;
    Ok(json!({
        "object": "benchmark_settings",
        "available": state.benchmarks_enabled(),
        "share": settings.share,
        "category": settings.category,
        "shared_at": settings.shared_at.map(|at| at.timestamp_millis()),
    }))
}

async fn settings_post(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    match settings_post_answer(&state, &project_id, &headers, &body).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn settings_post_answer(
    state: &AppState,
    project_id: &str,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<Value, V2Error> {
    let now = request_now(state);
    let mut client = database(state).await?;
    let principal = v2::principal(&client, state, headers, project_id, now).await?;
    let admin = match &principal {
        Principal::User { role, .. } => role == "admin",
        Principal::Key { .. } => {
            v2::allows(&principal, "project_configuration:projects:read_write")
        }
    };
    if !admin {
        return Err(V2Error::new(
            StatusCode::FORBIDDEN,
            "authorization_error",
            "Only project admins can change benchmark sharing.",
        ));
    }
    if !state.benchmarks_enabled() {
        return Err(V2Error::new(
            StatusCode::NOT_FOUND,
            "resource_missing",
            "Benchmarks are a FullRevenue Cloud feature.",
        ));
    }
    let (share, category) =
        parse_settings(&read_json(body)?).map_err(|issue| zod_issue(&issue.path, issue.message))?;
    if share && !is_category(category.as_deref()) {
        return Err(V2Error::param(
            "category: pick the app's category to share benchmarks.",
            "category",
        ));
    }
    if category.is_some() && !is_category(category.as_deref()) {
        return Err(V2Error::param(
            "category is not one of the benchmark categories.",
            "category",
        ));
    }
    let before = settings_of(&client, state, project_id).await?;
    let was_sharing = before["share"].as_bool().unwrap_or(false);
    let options = state.benchmark_options();
    bench_db::set_sharing(
        &mut client,
        project_id,
        share,
        category.as_deref(),
        now,
        options.and_then(|options| options.k),
        options.and_then(|options| options.k_deciles),
    )
    .await?;
    if share && !was_sharing {
        let (from, to) = fr_charts::benchmarks::window_days(now.timestamp_millis());
        let input = fr_db::charts::load(
            &client,
            &ChartLoadOptions {
                project_id: project_id.to_owned(),
                sandbox: false,
                now,
                currency: "USD".to_owned(),
                as_of: None,
                sources: ChartSources {
                    sdk_types: vec!["rc_ads_ad_revenue".to_owned()],
                    activity: Some((from, to)),
                    refund_requests: false,
                    attribute_keys: Vec::new(),
                },
            },
        )
        .await?;
        let min_sample = options
            .map(|options| options.min_sample.clone())
            .unwrap_or_default();
        let slices = project_benchmark_slices(&input, &min_sample);
        let day = fr_charts::time::iso_day(now.timestamp_millis());
        let category = category.as_deref().unwrap_or(ALL);
        bench_db::replace_project_values(&mut client, project_id, category, &day, now, &slices)
            .await?;
    }
    let body = settings_of(&client, state, project_id).await?;
    drop(client);
    Ok(body)
}

/// `Settings`: `{ share: boolean, category?: string | null }`, strict.
fn parse_settings(value: &Value) -> Result<(bool, Option<String>), fr_db::zod::Issue> {
    let Value::Object(object) = value else {
        return Err(fr_db::zod::expected(value, "object", ""));
    };
    let Some(share) = object.get("share") else {
        return Err(fr_db::zod::Issue::new("share", "Required"));
    };
    let Value::Bool(share) = share else {
        return Err(fr_db::zod::expected(share, "boolean", "share"));
    };
    let category = match object.get("category") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(Value::String(text)) => Some(Some(text.clone())),
        Some(other) => return Err(fr_db::zod::expected(other, "string", "category")),
    };
    if let Some(issue) = fr_db::zod::unknown_keys(object, &["share", "category"], "") {
        return Err(issue);
    }
    Ok((*share, category.flatten()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use fr_charts::benchmarks::benchmark_metric;

    fn at(value: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(value)
            .unwrap()
            .with_timezone(&Utc)
    }

    #[test]
    fn the_next_run_is_two_utc() {
        let now = at("2026-09-01T01:00:00Z");
        assert_eq!(
            next_run_at(now),
            at("2026-09-01T02:00:00Z").timestamp_millis()
        );
        let now = at("2026-09-01T03:00:00Z");
        assert_eq!(
            next_run_at(now),
            at("2026-09-02T02:00:00Z").timestamp_millis()
        );
    }

    #[test]
    fn settings_bodies_match_zod() {
        let error = parse_settings(&json!({})).expect_err("share required");
        assert_eq!(error.path, "share");
        assert_eq!(error.message, "Required");
        let error = parse_settings(&json!({"share": true, "extra": 1})).expect_err("strict");
        assert_eq!(error.message, "Unrecognized key(s) in object: 'extra'");
        let error = parse_settings(&json!({"share": "yes"})).expect_err("type");
        assert_eq!(error.message, "Expected boolean, received string");
        assert_eq!(
            parse_settings(&json!({"share": true, "category": null})).unwrap(),
            (true, None)
        );
        assert_eq!(
            parse_settings(&json!({"share": false, "category": "gaming"})).unwrap(),
            (false, Some("gaming".to_owned()))
        );
    }

    #[test]
    fn the_catalog_carries_the_chart_selectors() {
        let catalog = catalog_json();
        let initial = catalog
            .as_array()
            .unwrap()
            .iter()
            .find(|metric| metric["id"] == "initial_conversion")
            .unwrap();
        assert_eq!(
            initial["chart"],
            json!({"name": "initial_conversion", "selectors": {"conversion_timeframe": "7_days"}})
        );
        let arpu = catalog
            .as_array()
            .unwrap()
            .iter()
            .find(|metric| metric["id"] == "arpu")
            .unwrap();
        assert_eq!(arpu["chart"], json!({"name": "revenue"}));
        assert_eq!(arpu["better"], json!("higher"));
        let price = catalog
            .as_array()
            .unwrap()
            .iter()
            .find(|metric| metric["id"] == "price_annual")
            .unwrap();
        assert_eq!(price["chart"], Value::Null);
        assert_eq!(price["better"], json!("neutral"));
    }

    #[test]
    fn metric_ids_exist() {
        assert!(benchmark_metric("churn").is_some());
        assert!(benchmark_metric("nope").is_none());
    }
}
