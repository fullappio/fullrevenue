//! Daily chart rollups' build job (`services/charts/rollups.ts`, `refreshRollups` and
//! `runRollupJob`), with revenuedot/revenuedot#146: a build reads customers in batches so memory
//! stays bounded whatever the project's size.
//!
//! Nothing is incremental. For each project and environment whose charts were viewed
//! (`realtime=false`) since its last build, and in the last day, the job rebuilds every day from
//! scratch at most every [`REBUILD_MS`] into a new generation, as of one `now` (the build's start).
//! A build reads [`BATCH_CUSTOMERS`] customers at a time with their rows, computes their days and
//! adds them into a running total (every stored value is a sum over customers; rates are computed
//! again from their summed parts at the end). A build that does not fit in a run's budget saves its
//! place (`build_cursor`, the last customer id added) and total (`build_partial`) and continues on the
//! next run under a lease, reading only rows recorded by its start. When the last batch is added the
//! days are written and the state switches to the new generation in one statement, only if the run
//! still holds the lease; the replaced generation is deleted when the next build starts, so a request
//! reading during the switch still finds its days (`fr_db::charts::chart_from_rollups`).
//!
//! D1 has no interactive transaction: the TypeScript writes the days in one transaction that first
//! renews the lease; here the lease is renewed, then the days go in one atomic batch.

use std::collections::BTreeMap;

use chrono::{DateTime, Duration, Utc};
use fr_charts::RollupDay;
use fr_db::charts::{AD_TYPES, ChartLoadOptions, ChartSources, CustomerBatch, STALE_MS};
use fr_db::models::QueryError;
use fr_db::{Executor, Row, Statement, Value as DbValue};
use serde::Serialize;
use serde_json::Value;

/// A served generation older than this is rebuilt (when viewed since).
pub const REBUILD_MS: i64 = 15 * 60_000;
/// Customers per batch: a 200,000-customer project builds within a 96 MB heap at this size.
pub const BATCH_CUSTOMERS: i64 = 2_000;
/// Only projects viewed in the last day are built.
const VIEW_WINDOW_MS: i64 = 24 * 3_600_000;
/// Rollups of projects not viewed for a week are deleted.
const FORGET_MS: i64 = 7 * 24 * 3_600_000;
const LEASE_MS: i64 = 3 * 60_000;
const DAY: i64 = 86_400_000;
/// Rows per insert statement (5 parameters each: D1 binds at most 100 per statement).
const INSERT_ROWS: usize = 15;

fn day_start(ms: i64) -> i64 {
    ms.div_euclid(DAY) * DAY
}

/// The wall clock in ms (`Date.now()`): leases and budgets are measured on it, not on `now`.
pub(crate) fn wall_ms() -> i64 {
    Utc::now().timestamp_millis()
}

fn at(ms: i64) -> DateTime<Utc> {
    DateTime::from_timestamp_millis(ms).unwrap_or_default()
}

/// One `chart_rollup_state` row.
#[derive(Debug, Clone)]
struct State {
    generation: Option<i64>,
    version: Option<String>,
    computed_at: Option<DateTime<Utc>>,
    switched_at: Option<DateTime<Utc>>,
    viewed_at: Option<DateTime<Utc>>,
    build_generation: Option<i64>,
    build_version: Option<String>,
    build_now: Option<DateTime<Utc>>,
    build_rows_at: Option<DateTime<Utc>>,
    build_cursor: Option<String>,
    build_partial: Option<Value>,
    build_runs: i64,
    build_ms: i64,
}

const STATE_COLUMNS: &str = "generation, version, computed_at, switched_at, viewed_at, \
     build_generation, build_version, build_now, build_rows_at, build_cursor, build_partial, \
     build_runs, build_ms";

fn state_of(row: &Row) -> State {
    State {
        generation: row.get("generation"),
        version: row.get("version"),
        computed_at: row.get("computed_at"),
        switched_at: row.get("switched_at"),
        viewed_at: row.get("viewed_at"),
        build_generation: row.get("build_generation"),
        build_version: row.get("build_version"),
        build_now: row.get("build_now"),
        build_rows_at: row.get("build_rows_at"),
        build_cursor: row.get("build_cursor"),
        build_partial: row.get("build_partial"),
        build_runs: row.get("build_runs"),
        build_ms: row.get("build_ms"),
    }
}

/// `rebuildDue`: no generation served, one of other code, or the served one switched to
/// [`REBUILD_MS`] ago (or built on an earlier UTC day) and viewed since.
fn rebuild_due(s: &State, now: DateTime<Utc>) -> bool {
    let (Some(_), Some(version), Some(switched), Some(computed)) =
        (s.generation, &s.version, s.switched_at, s.computed_at)
    else {
        return true;
    };
    if version != fr_charts::ROLLUP_VERSION {
        return true;
    }
    s.viewed_at.is_some_and(|viewed| viewed > switched)
        && ((now - switched).num_milliseconds() >= REBUILD_MS
            || day_start(computed.timestamp_millis()) < day_start(now.timestamp_millis()))
}

/// What one [`refresh_rollups`] did.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct BuildResult {
    pub days: usize,
    pub done: bool,
    pub started: bool,
    pub skipped: bool,
    pub busy: bool,
    pub runs: i64,
    pub ms: i64,
    pub batches: usize,
}

fn busy() -> BuildResult {
    BuildResult {
        skipped: true,
        busy: true,
        ..BuildResult::default()
    }
}

/// The lease is gone (another run took over, or this one ran past it).
#[derive(Debug)]
struct LeaseLost;

enum BuildError {
    Lost,
    Query(QueryError),
}

impl From<QueryError> for BuildError {
    fn from(error: QueryError) -> Self {
        Self::Query(error)
    }
}

impl From<fr_db::DbError> for BuildError {
    fn from(error: fr_db::DbError) -> Self {
        Self::Query(error.into())
    }
}

impl From<LeaseLost> for BuildError {
    fn from(_: LeaseLost) -> Self {
        Self::Lost
    }
}

/// `claim`: takes the project's lease (measured on the wall clock), creating the state row on first
/// use; `None` when another run holds it.
async fn claim(
    client: &fr_db::Client,
    project_id: &str,
    sandbox: bool,
) -> Result<Option<(State, String)>, QueryError> {
    let t = at(wall_ms());
    client
        .execute(
            "insert into chart_rollup_state (project_id, is_sandbox, updated_at) \
             values ($1, $2, $3) on conflict do nothing",
            &[&project_id, &sandbox, &t],
        )
        .await?;
    let token = fr_db::purchases::new_id(client, "lease_", 12).await?;
    let row = client
        .query_opt(
            &format!(
                "update chart_rollup_state set lease_token = $3, lease_until = $4, updated_at = $5 \
                 where project_id = $1 and is_sandbox = $2 \
                   and (lease_until is null or lease_until < $5) \
                 returning {STATE_COLUMNS}"
            ),
            &[
                &project_id,
                &sandbox,
                &token,
                &(t + Duration::milliseconds(LEASE_MS)),
                &t,
            ],
        )
        .await?;
    Ok(row.map(|row| (state_of(&row), token)))
}

/// Renews the lease, or [`LeaseLost`].
async fn renew(
    client: &fr_db::Client,
    project_id: &str,
    sandbox: bool,
    token: &str,
) -> Result<(), BuildError> {
    let held = client
        .execute(
            "update chart_rollup_state set lease_until = $4 \
             where project_id = $1 and is_sandbox = $2 and lease_token = $3",
            &[&project_id, &sandbox, &token, &at(wall_ms() + LEASE_MS)],
        )
        .await?;
    if held == 0 {
        return Err(LeaseLost.into());
    }
    Ok(())
}

fn partial_to_json(acc: &BTreeMap<i64, RollupDay>) -> Value {
    Value::Array(
        acc.iter()
            .map(|(day, data)| serde_json::json!([day, data]))
            .collect(),
    )
}

fn partial_from_json(value: &Value) -> BTreeMap<i64, RollupDay> {
    let mut acc = BTreeMap::new();
    for pair in value.as_array().into_iter().flatten() {
        let (Some(day), Some(data)) = (pair.get(0).and_then(Value::as_i64), pair.get(1)) else {
            continue;
        };
        let mut out = RollupDay::new();
        for (key, values) in data.as_object().into_iter().flatten() {
            out.insert(
                key.clone(),
                values
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(Value::as_f64)
                    .collect(),
            );
        }
        acc.insert(day, out);
    }
    acc
}

/// `refreshRollups`: works on one project and environment until `deadline` (a wall-clock ms):
/// starts a new generation when one is due (or `force`), continues a build in progress, and
/// switches to it when complete. `batch_customers` sets the batch size (tests).
pub(crate) async fn refresh_rollups(
    client: &fr_db::Client,
    project_id: &str,
    sandbox: bool,
    now: DateTime<Utc>,
    deadline: i64,
    force: bool,
    batch_customers: Option<i64>,
) -> Result<BuildResult, QueryError> {
    let Some((state, token)) = claim(client, project_id, sandbox).await? else {
        return Ok(busy());
    };
    match build(
        client,
        project_id,
        sandbox,
        now,
        deadline,
        force,
        batch_customers,
        &state,
        &token,
    )
    .await
    {
        Ok(result) => Ok(result),
        Err(BuildError::Lost) => Ok(busy()),
        Err(BuildError::Query(error)) => {
            let _ = release(client, project_id, sandbox, &token).await;
            Err(error)
        }
    }
}

/// Gives the lease back without touching the build.
async fn release(
    client: &fr_db::Client,
    project_id: &str,
    sandbox: bool,
    token: &str,
) -> Result<(), QueryError> {
    client
        .execute(
            "update chart_rollup_state set lease_token = null, lease_until = null, \
             updated_at = $4 where project_id = $1 and is_sandbox = $2 and lease_token = $3",
            &[&project_id, &sandbox, &token, &at(wall_ms())],
        )
        .await?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn build(
    client: &fr_db::Client,
    project_id: &str,
    sandbox: bool,
    now: DateTime<Utc>,
    deadline: i64,
    force: bool,
    batch_customers: Option<i64>,
    state: &State,
    token: &str,
) -> Result<BuildResult, BuildError> {
    let run_started = wall_ms();
    // A paused build always has a place and a running total; a build of other code starts again.
    let in_progress = state.build_generation.is_some()
        && state.build_now.is_some()
        && state.build_rows_at.is_some()
        && state.build_cursor.is_some()
        && state.build_partial.is_some()
        && state.build_version.as_deref() == Some(fr_charts::ROLLUP_VERSION);
    let due = rebuild_due(state, now);
    let mut started = false;
    let mut after: Option<String> = None;
    let mut acc: BTreeMap<i64, RollupDay> = BTreeMap::new();
    let (generation, build_now, rows_at) = if !in_progress || force {
        if !due && !force {
            release(client, project_id, sandbox, token).await?;
            return Ok(BuildResult {
                done: true,
                skipped: true,
                ..BuildResult::default()
            });
        }
        let generation = state
            .generation
            .unwrap_or(0)
            .max(state.build_generation.unwrap_or(0))
            + 1;
        // Rows are stamped by the database (or the app, whose clock agrees): the database's clock
        // bounds what this build reads.
        let rows_at: DateTime<Utc> = client
            .query_one("select now() as now", &[])
            .await?
            .get("now");
        started = true;
        // Every generation but the served one: the one it replaced, and a stopped build's rows.
        client
            .execute(
                "delete from chart_rollups where project_id = $1 and is_sandbox = $2 \
                 and generation <> $3",
                &[&project_id, &sandbox, &state.generation.unwrap_or(-1)],
            )
            .await?;
        (generation, now, rows_at)
    } else {
        after = state.build_cursor.clone();
        acc = partial_from_json(state.build_partial.as_ref().unwrap_or(&Value::Null));
        (
            state.build_generation.unwrap_or(1),
            state.build_now.unwrap_or(now),
            state.build_rows_at.unwrap_or(now),
        )
    };
    let end = day_start(build_now.timestamp_millis()) + DAY;
    let size = batch_customers.unwrap_or(BATCH_CUSTOMERS).max(1);
    // Google Play's $1M tier depends on all of the environment's sales, not only a batch's.
    let play_tier =
        fr_db::charts::play_tier_crossings_of(client, project_id, sandbox, Some(rows_at)).await?;
    let options = ChartLoadOptions {
        project_id: project_id.to_owned(),
        sandbox,
        now: build_now,
        currency: "USD".to_owned(),
        as_of: Some(rows_at),
        sources: ChartSources {
            sdk_types: AD_TYPES.iter().map(|t| (*t).to_owned()).collect(),
            activity: None,
            refund_requests: false,
            attribute_keys: Vec::new(),
        },
    };
    let mut batches = 0;
    loop {
        let up_to = fr_db::charts::batch_end(client, project_id, after.as_deref(), size).await?;
        // Every batch reads the rows as of the build's `now`: the generation is one computation.
        let batch = CustomerBatch {
            after: after.clone(),
            up_to: up_to.clone(),
            play_tier: play_tier.clone(),
        };
        let input = fr_db::charts::load_batch(client, &options, &batch).await?;
        if let Some(from) = fr_charts::first_data_day(&input)
            && from < end
        {
            fr_charts::add_rollup_days(&mut acc, fr_charts::compute_rollup_days(&input, from, end));
        }
        batches += 1;
        // A run that lost the lease (it took too long) stops instead of writing on.
        renew(client, project_id, sandbox, token).await?;
        let Some(up_to) = up_to else {
            break;
        };
        after = Some(up_to);
        if wall_ms() > deadline {
            let ms = wall_ms() - run_started;
            let runs = if started { 0 } else { state.build_runs } + 1;
            let total_ms = if started { 0 } else { state.build_ms } + ms;
            // Paused: only the build's own columns; the served generation stays as it is.
            client
                .execute(
                    "update chart_rollup_state set build_version = $4, build_generation = $5, \
                     build_now = $6, build_rows_at = $7, build_cursor = $8, build_partial = $9, \
                     build_runs = $10, build_ms = $11, lease_token = null, lease_until = null, \
                     updated_at = $12 \
                     where project_id = $1 and is_sandbox = $2 and lease_token = $3",
                    &[
                        &project_id,
                        &sandbox,
                        &token,
                        &fr_charts::ROLLUP_VERSION,
                        &generation,
                        &build_now,
                        &rows_at,
                        &after,
                        &partial_to_json(&acc),
                        &runs,
                        &total_ms,
                        &at(wall_ms()),
                    ],
                )
                .await?;
            return Ok(BuildResult {
                started,
                batches,
                ..BuildResult::default()
            });
        }
    }
    fr_charts::finish_rollup_days(&mut acc);
    let days = acc.len();
    renew(client, project_id, sandbox, token).await?;
    let rows: Vec<(i64, RollupDay)> = acc.into_iter().collect();
    let statements: Vec<Statement> = rows
        .chunks(INSERT_ROWS)
        .map(|chunk| {
            let values = (0..chunk.len())
                .map(|i| {
                    let b = i * 5;
                    format!(
                        "(${}, ${}, ${}, ${}, ${})",
                        b + 1,
                        b + 2,
                        b + 3,
                        b + 4,
                        b + 5
                    )
                })
                .collect::<Vec<_>>()
                .join(", ");
            let params = chunk.iter().flat_map(|(day, data)| {
                [
                    DbValue::Text(project_id.to_owned()),
                    DbValue::Bool(sandbox),
                    DbValue::Int(generation),
                    DbValue::Int(*day),
                    DbValue::Json(serde_json::to_value(data).unwrap_or(Value::Null)),
                ]
            });
            Statement::new(
                format!(
                    "insert into chart_rollups (project_id, is_sandbox, generation, day_ms, data) \
                     values {values} on conflict (project_id, is_sandbox, generation, day_ms) \
                     do update set data = excluded.data"
                ),
                params.collect::<Vec<_>>(),
            )
        })
        .collect();
    if !statements.is_empty() {
        client.batch(&statements).await?;
    }
    let runs = if started { 0 } else { state.build_runs } + 1;
    let ms = if started { 0 } else { state.build_ms } + (wall_ms() - run_started);
    // Complete: serve the new generation, in one statement and only under the lease. On the app's
    // clock, like the requests that measure freshness from it.
    let switched_at = now;
    let switched = client
        .execute(
            "update chart_rollup_state set generation = $4, version = $5, computed_at = $6, \
             switched_at = $7, rows_at = $8, build_generation = null, build_version = null, \
             build_now = null, build_rows_at = null, build_cursor = null, build_partial = null, \
             build_runs = 0, build_ms = 0, lease_token = null, lease_until = null, updated_at = $9 \
             where project_id = $1 and is_sandbox = $2 and lease_token = $3",
            &[
                &project_id,
                &sandbox,
                &token,
                &generation,
                &fr_charts::ROLLUP_VERSION,
                &build_now,
                &switched_at,
                &rows_at,
                &at(wall_ms()),
            ],
        )
        .await?;
    if switched == 0 {
        return Ok(busy());
    }
    let wall = (switched_at - build_now).num_milliseconds();
    if wall > STALE_MS {
        eprintln!(
            "rollups: slow build {}",
            serde_json::json!({
                "project": project_id,
                "env": if sandbox { "sandbox" } else { "production" },
                "runs": runs, "ms": ms, "wall_ms": wall,
            })
        );
    }
    Ok(BuildResult {
        days,
        done: true,
        started,
        runs,
        ms,
        batches,
        ..BuildResult::default()
    })
}

/// What one [`run_rollup_job`] did.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct RollupRun {
    pub builds: usize,
    pub days: usize,
    pub skipped: usize,
    pub pending: usize,
    pub busy: usize,
    pub forgotten: usize,
}

impl RollupRun {
    pub fn is_quiet(&self) -> bool {
        *self == Self::default()
    }
}

/// `runRollupJob`: the projects and environments viewed in the last day that have work (a build in
/// progress or a new generation due, none whose lease another run holds), the least recently
/// worked on first, within `budget_ms`. Rollups of projects not viewed for a week are deleted.
pub(crate) async fn run_rollup_job(
    client: &fr_db::Client,
    now: DateTime<Utc>,
    budget_ms: i64,
    batch_customers: Option<i64>,
) -> Result<RollupRun, QueryError> {
    let deadline = wall_ms() + budget_ms;
    let mut out = RollupRun::default();
    let forget_before = now - Duration::milliseconds(FORGET_MS);
    let stale = client
        .query(
            "select project_id, is_sandbox from chart_rollup_state \
             where viewed_at is null or viewed_at < $1",
            &[&forget_before],
        )
        .await?;
    for row in &stale {
        let project_id: String = row.get("project_id");
        let sandbox: bool = row.get("is_sandbox");
        // Re-checked in the delete: a view since the select keeps the project.
        let gone = client
            .execute(
                "delete from chart_rollup_state where project_id = $1 and is_sandbox = $2 \
                 and (viewed_at is null or viewed_at < $3)",
                &[&project_id, &sandbox, &forget_before],
            )
            .await?;
        if gone == 0 {
            continue;
        }
        client
            .execute(
                "delete from chart_rollups where project_id = $1 and is_sandbox = $2",
                &[&project_id, &sandbox],
            )
            .await?;
        out.forgotten += 1;
    }
    let t = at(wall_ms());
    let pairs = client
        .query(
            "select project_id, is_sandbox from chart_rollup_state \
             where viewed_at >= $1 and (lease_until is null or lease_until < $2) \
               and (build_generation is not null or generation is null \
                 or version is null or version <> $3 or switched_at is null \
                 or (viewed_at > switched_at and (switched_at < $4 or computed_at < $5))) \
             order by updated_at",
            &[
                &(now - Duration::milliseconds(VIEW_WINDOW_MS)),
                &t,
                &fr_charts::ROLLUP_VERSION,
                &(now - Duration::milliseconds(REBUILD_MS)),
                &at(day_start(now.timestamp_millis())),
            ],
        )
        .await?;
    for row in &pairs {
        if wall_ms() > deadline {
            break;
        }
        let project_id: String = row.get("project_id");
        let sandbox: bool = row.get("is_sandbox");
        match refresh_rollups(
            client,
            &project_id,
            sandbox,
            now,
            deadline,
            false,
            batch_customers,
        )
        .await
        {
            Ok(result) => {
                if result.busy {
                    out.busy += 1;
                } else if result.skipped {
                    out.skipped += 1;
                } else if !result.done {
                    out.pending += 1;
                }
                out.days += result.days;
                if result.done && !result.skipped {
                    out.builds += 1;
                    eprintln!(
                        "rollups {}",
                        serde_json::json!({
                            "project": project_id,
                            "env": if sandbox { "sandbox" } else { "production" },
                            "runs": result.runs, "ms": result.ms,
                        })
                    );
                }
            }
            Err(error) => eprintln!(
                "rollups: {project_id} ({}) failed: {error}",
                if sandbox { "sandbox" } else { "production" }
            ),
        }
    }
    Ok(out)
}
