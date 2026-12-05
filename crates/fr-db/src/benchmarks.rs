//! Benchmarks storage and the parts of `apps/server/src/services/benchmarks.ts` that touch the
//! database: the project's sharing settings, its stored slices, the published peer percentiles and
//! the nightly run marker.
//!
//! The pure maths is [`fr_charts::benchmarks`]. The nightly job (`runBenchmarkJob`) and the opt-out
//! rebuild's ordering live in the handler this module serves; what is here is the SQL both need.

use crate::db::Row;
use chrono::{DateTime, Utc};
use serde_json::{Map, Value, json};

use fr_charts::benchmarks::{
    ALL, BenchmarkAggregate, BenchmarkContribution, BenchmarkSlice, MetricValue, MetricValues,
    aggregate_benchmarks,
};

use crate::client::Client;
use crate::db::{Executor, Statement, Value as DbValue};
use crate::models::QueryError;

/// The project's benchmark sharing columns.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BenchmarkSettings {
    pub share: bool,
    pub category: Option<String>,
    pub shared_at: Option<DateTime<Utc>>,
}

pub async fn project_settings(
    client: &Client,
    project_id: &str,
) -> Result<BenchmarkSettings, QueryError> {
    let row = client
        .query_opt(
            "select benchmarks_share, benchmarks_category, benchmarks_shared_at from projects \
             where id = $1 limit 1",
            &[&project_id],
        )
        .await?;
    Ok(row
        .map(|row| BenchmarkSettings {
            share: row.get("benchmarks_share"),
            category: row.get("benchmarks_category"),
            shared_at: row.get("benchmarks_shared_at"),
        })
        .unwrap_or_default())
}

/// `setBenchmarkSharing`: writes the sharing toggle and category. Turning sharing on sets
/// `shared_at` the first time; turning it off clears it, deletes the project's values and rebuilds
/// the aggregates when there were any.
pub async fn set_sharing(
    client: &mut Client,
    project_id: &str,
    share: bool,
    category: Option<&str>,
    now: DateTime<Utc>,
    k: Option<i64>,
    k_deciles: Option<i64>,
) -> Result<(), QueryError> {
    let current = project_settings(client, project_id).await?;
    let shared_at = if share {
        if current.share {
            current.shared_at
        } else {
            Some(now)
        }
    } else {
        None
    };
    client
        .execute(
            "update projects set benchmarks_share = $2, benchmarks_category = $3, \
             benchmarks_shared_at = $4 where id = $1",
            &[&project_id, &share, &category, &shared_at],
        )
        .await?;
    if !share {
        let removed = client
            .execute(
                "delete from benchmark_project_values where project_id = $1",
                &[&project_id],
            )
            .await?;
        if removed > 0 {
            rebuild_aggregates(client, now, k, k_deciles).await?;
        }
    } else if current.share && current.category.as_deref() != category {
        client
            .execute(
                "update benchmark_project_values set category = $2 where project_id = $1",
                &[&project_id, &category],
            )
            .await?;
    }
    Ok(())
}

fn metrics_json(metrics: &MetricValues) -> Value {
    let mut out = Map::new();
    for (id, metric) in metrics {
        out.insert(
            id.clone(),
            json!({
                "value": metric.value.map(crate::js::number).unwrap_or(Value::Null),
                "sample": metric.sample,
            }),
        );
    }
    Value::Object(out)
}

/// `computeProjectBenchmarks`'s write half: replace the project's slices, but only while it still
/// shares. The delete and the inserts are one `batch`, which is atomic on both backends; each
/// statement carries the same share guard, so a project that stopped sharing keeps its old values
/// (the batch writes nothing).
pub async fn replace_project_values(
    client: &mut Client,
    project_id: &str,
    category: &str,
    day: &str,
    now: DateTime<Utc>,
    slices: &[BenchmarkSlice],
) -> Result<bool, QueryError> {
    let shares = "exists (select 1 from projects where id = $1 and benchmarks_share = true)";
    let mut statements = vec![Statement::new(
        format!("delete from benchmark_project_values where project_id = $1 and {shares}"),
        [DbValue::Text(project_id.to_owned())],
    )];
    for slice in slices {
        statements.push(Statement::new(
            format!(
                "insert into benchmark_project_values \
                 (project_id, platform, country, category, metrics, computed_on, computed_at) \
                 select $1, $2, $3, $4, $5, $6, $7 where {shares}"
            ),
            [
                DbValue::Text(project_id.to_owned()),
                DbValue::Text(slice.platform.clone()),
                DbValue::Text(slice.country.clone()),
                DbValue::Text(category.to_owned()),
                DbValue::Json(metrics_json(&slice.metrics)),
                DbValue::Text(day.to_owned()),
                DbValue::Timestamp(now),
            ],
        ));
    }
    client.batch(&statements).await?;
    let row = client
        .query_opt(
            "select benchmarks_share from projects where id = $1 limit 1",
            &[&project_id],
        )
        .await?;
    Ok(row.is_some_and(|row| row.get::<_, bool>("benchmarks_share")))
}

/// One stored slice (`benchmark_project_values`).
#[derive(Debug, Clone, PartialEq)]
pub struct ProjectValueRow {
    pub category: String,
    pub metrics: Value,
    pub computed_at: DateTime<Utc>,
}

pub async fn project_values(
    client: &Client,
    project_id: &str,
    platform: &str,
    country: &str,
) -> Result<Option<ProjectValueRow>, QueryError> {
    let row = client
        .query_opt(
            "select category, metrics, computed_at from benchmark_project_values \
             where project_id = $1 and platform = $2 and country = $3 limit 1",
            &[&project_id, &platform, &country],
        )
        .await?;
    Ok(row.map(|row| ProjectValueRow {
        category: row.get("category"),
        metrics: row.get("metrics"),
        computed_at: row.get("computed_at"),
    }))
}

/// Read a stored `metrics` object (`{ id: { value, sample } }`) tolerantly, like the TypeScript's
/// cast: unknown ids stay, malformed entries are skipped.
pub fn parse_metric_values(value: &Value) -> MetricValues {
    let mut out = MetricValues::new();
    let Value::Object(entries) = value else {
        return out;
    };
    for (id, entry) in entries {
        let Value::Object(entry) = entry else {
            continue;
        };
        let value = entry
            .get("value")
            .and_then(Value::as_f64)
            .filter(|value| value.is_finite());
        let sample = entry
            .get("sample")
            .and_then(Value::as_i64)
            .or_else(|| {
                entry
                    .get("sample")
                    .and_then(Value::as_f64)
                    .map(|value| value as i64)
            })
            .unwrap_or(0);
        out.insert(id.clone(), MetricValue { value, sample });
    }
    out
}

/// One `benchmark_aggregates` row.
#[derive(Debug, Clone, PartialEq)]
pub struct AggregateRow {
    pub category: String,
    pub platform: String,
    pub country: String,
    pub metric: String,
    pub projects: i64,
    pub p10: Option<f64>,
    pub p25: f64,
    pub p50: f64,
    pub p75: f64,
    pub p90: Option<f64>,
}

fn aggregate_row(row: &Row) -> AggregateRow {
    AggregateRow {
        category: row.get("category"),
        platform: row.get("platform"),
        country: row.get("country"),
        metric: row.get("metric"),
        projects: i64::from(row.get::<_, i32>("projects")),
        p10: row.get("p10"),
        p25: row.get("p25"),
        p50: row.get("p50"),
        p75: row.get("p75"),
        p90: row.get("p90"),
    }
}

pub async fn aggregates(
    client: &Client,
    category: &str,
    platform: &str,
    country: &str,
) -> Result<Vec<AggregateRow>, QueryError> {
    let rows = client
        .query(
            "select category, platform, country, metric, projects, p10, p25, p50, p75, p90 \
             from benchmark_aggregates \
             where category = $1 and platform = $2 and country = $3",
            &[&category, &platform, &country],
        )
        .await?;
    Ok(rows.iter().map(aggregate_row).collect())
}

/// `published`: the distinct `(platform, country)` groups that are published for a category.
pub async fn published_slices(
    client: &Client,
    category: &str,
    k: i64,
) -> Result<Vec<(String, String)>, QueryError> {
    let rows = client
        .query(
            "select distinct platform, country from benchmark_aggregates \
             where category = $1 and projects >= $2",
            &[&category, &(k as i32)],
        )
        .await?;
    Ok(rows
        .into_iter()
        .map(|row| (row.get("platform"), row.get("country")))
        .collect())
}

/// `mine`: the slices the project has values for.
pub async fn project_slices(
    client: &Client,
    project_id: &str,
) -> Result<Vec<(String, String)>, QueryError> {
    let rows = client
        .query(
            "select platform, country from benchmark_project_values where project_id = $1",
            &[&project_id],
        )
        .await?;
    Ok(rows
        .into_iter()
        .map(|row| (row.get("platform"), row.get("country")))
        .collect())
}

/// The latest run that rebuilt the aggregates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunRow {
    pub day: String,
    pub aggregated_at: Option<DateTime<Utc>>,
}

pub async fn last_aggregated_run(client: &Client) -> Result<Option<RunRow>, QueryError> {
    let row = client
        .query_opt(
            "select day, aggregated_at from benchmark_runs where aggregated_at is not null \
             order by day desc limit 1",
            &[],
        )
        .await?;
    Ok(row.map(|row| RunRow {
        day: row.get("day"),
        aggregated_at: row.get("aggregated_at"),
    }))
}

/// `rebuildAggregates`: replace every published group from the values of projects that share now.
///
/// The TypeScript holds an advisory lock and one transaction; on SQLite the read happens first and
/// the replace is a single atomic `batch`, which serializes with every other writer.
pub async fn rebuild_aggregates(
    client: &mut Client,
    now: DateTime<Utc>,
    k: Option<i64>,
    k_deciles: Option<i64>,
) -> Result<usize, QueryError> {
    let day = fr_charts::time::iso_day(now.timestamp_millis());
    let rows = client
        .query(
            "select v.project_id, p.owner_user_id, v.platform, v.country, v.metrics, \
             p.benchmarks_category from benchmark_project_values v \
             inner join projects p on p.id = v.project_id \
             where p.benchmarks_share = true and p.benchmarks_category is not null",
            &[],
        )
        .await?;
    let contributions: Vec<BenchmarkContribution> = rows
        .iter()
        .map(|row| {
            let metrics: Value = row.get("metrics");
            BenchmarkContribution {
                project_id: row.get("project_id"),
                owner: row
                    .get::<_, Option<String>>("owner_user_id")
                    .map(|owner| format!("user:{owner}")),
                category: row
                    .get::<_, Option<String>>("benchmarks_category")
                    .unwrap_or_else(|| ALL.to_owned()),
                platform: row.get("platform"),
                country: row.get("country"),
                metrics: parse_metric_values(&metrics),
            }
        })
        .collect();
    let groups = aggregate_benchmarks(&contributions, k, k_deciles);
    let mut statements = vec![Statement::sql("delete from benchmark_aggregates")];
    for group in &groups {
        statements.push(Statement::new(
            "insert into benchmark_aggregates \
             (category, platform, country, metric, projects, p10, p25, p50, p75, p90, \
             computed_on) values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)",
            [
                DbValue::Text(group.category.clone()),
                DbValue::Text(group.platform.clone()),
                DbValue::Text(group.country.clone()),
                DbValue::Text(group.metric.clone()),
                DbValue::Int(group.projects),
                option_real(group.p10),
                DbValue::Real(group.p25),
                DbValue::Real(group.p50),
                DbValue::Real(group.p75),
                option_real(group.p90),
                DbValue::Text(day.clone()),
            ],
        ));
    }
    client.batch(&statements).await?;
    Ok(groups.len())
}

/// An optional percentile as the value a driver binds.
fn option_real(value: Option<f64>) -> DbValue {
    value.map_or(DbValue::Null, DbValue::Real)
}

/// Serialize an aggregate for the API (`projects`, `p10` … `p90`), numbers written like
/// `JSON.stringify`.
pub fn aggregate_json(group: &AggregateRow) -> Value {
    json!({
        "projects": group.projects,
        "p10": group.p10.map(crate::js::number).unwrap_or(Value::Null),
        "p25": crate::js::number(group.p25),
        "p50": crate::js::number(group.p50),
        "p75": crate::js::number(group.p75),
        "p90": group.p90.map(crate::js::number).unwrap_or(Value::Null),
    })
}

/// `groupForComparison`: the aggregates keyed by metric.
pub fn aggregates_by_metric(
    rows: &[AggregateRow],
) -> std::collections::HashMap<String, BenchmarkAggregate> {
    rows.iter()
        .map(|row| {
            (
                row.metric.clone(),
                BenchmarkAggregate {
                    category: row.category.clone(),
                    platform: row.platform.clone(),
                    country: row.country.clone(),
                    metric: row.metric.clone(),
                    projects: row.projects,
                    p10: row.p10,
                    p25: row.p25,
                    p50: row.p50,
                    p75: row.p75,
                    p90: row.p90,
                },
            )
        })
        .collect()
}

/// `insert(RUNS).values({ day, startedAt }).onConflictDoNothing()`: marks today's run as started.
pub async fn start_run(client: &Client, day: &str, now: DateTime<Utc>) -> Result<(), QueryError> {
    client
        .execute(
            "insert into benchmark_runs (day, started_at) values ($1, $2) \
             on conflict (day) do nothing",
            &[&day, &now],
        )
        .await?;
    Ok(())
}

/// Today's run row, once it exists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunState {
    pub aggregated_at: Option<DateTime<Utc>>,
}

pub async fn run_state(client: &Client, day: &str) -> Result<Option<RunState>, QueryError> {
    let row = client
        .query_opt(
            "select aggregated_at from benchmark_runs where day = $1 limit 1",
            &[&day],
        )
        .await?;
    Ok(row.map(|row| RunState {
        aggregated_at: row.get("aggregated_at"),
    }))
}

/// `update(RUNS).set({ aggregatedAt, groups, projects })`.
pub async fn finish_run(
    client: &Client,
    day: &str,
    now: DateTime<Utc>,
    groups: usize,
) -> Result<(), QueryError> {
    client
        .execute(
            "update benchmark_runs set aggregated_at = $2, groups = $3, projects = \
             (select count(distinct project_id)::int from benchmark_project_values) \
             where day = $1",
            &[&day, &now, &(groups as i32)],
        )
        .await?;
    Ok(())
}

/// A project the nightly job still has to compute today: it shares, has a category, and has no
/// whole-project slice computed today (or none at all). Oldest computation first, then id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DueProject {
    pub id: String,
    pub category: String,
}

pub async fn next_due_project(
    client: &Client,
    day: &str,
) -> Result<Option<DueProject>, QueryError> {
    let row = client
        .query_opt(
            "select p.id, p.benchmarks_category as category from projects p \
             left join benchmark_project_values v on v.project_id = p.id \
             and v.platform = $2 and v.country = $2 \
             where p.benchmarks_share = true and p.benchmarks_category is not null \
             and (v.computed_on is null or v.computed_on < $1) \
             order by v.computed_at asc, p.id asc limit 1",
            &[&day, &ALL],
        )
        .await?;
    Ok(row.map(|row| DueProject {
        id: row.get("id"),
        category: row.get("category"),
    }))
}

/// The job's "attempted today" marker: delete the project's values and, while it still shares, insert
/// one empty whole-project row for `day`. A computation cut off by a CPU limit then counts as done
/// today with no values instead of retrying forever.
pub async fn mark_project_attempted(
    client: &mut Client,
    project_id: &str,
    category: &str,
    day: &str,
    now: DateTime<Utc>,
) -> Result<(), QueryError> {
    let shares = "exists (select 1 from projects where id = $1 and benchmarks_share = true)";
    client
        .batch(&[
            Statement::new(
                format!("delete from benchmark_project_values where project_id = $1 and {shares}"),
                [DbValue::Text(project_id.to_owned())],
            ),
            Statement::new(
                format!(
                    "insert into benchmark_project_values \
                     (project_id, platform, country, category, metrics, computed_on, computed_at) \
                     select $1, $2, $2, $3, $4, $5, $6 where {shares}"
                ),
                [
                    DbValue::Text(project_id.to_owned()),
                    DbValue::Text(ALL.to_owned()),
                    DbValue::Text(category.to_owned()),
                    DbValue::Json(serde_json::json!({})),
                    DbValue::Text(day.to_owned()),
                    DbValue::Timestamp(now),
                ],
            ),
        ])
        .await?;
    Ok(())
}

/// `pruneBenchmarkValues`: projects that stopped existing or sharing keep no values.
pub async fn prune_values(client: &Client) -> Result<(), QueryError> {
    client
        .execute(
            "delete from benchmark_project_values where not exists \
             (select 1 from projects p where p.id = benchmark_project_values.project_id \
              and p.benchmarks_share = true)",
            &[],
        )
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stored_metric_values_are_read_tolerantly() {
        let value = json!({
            "churn": { "value": 4.5, "sample": 120 },
            "arpu": { "value": null, "sample": 0 },
            "unknown": { "value": 1 },
            "broken": 3,
        });
        let metrics = parse_metric_values(&value);
        assert_eq!(metrics.get("churn").unwrap().value, Some(4.5));
        assert_eq!(metrics.get("churn").unwrap().sample, 120);
        assert_eq!(metrics.get("arpu").unwrap().value, None);
        assert_eq!(metrics.get("unknown").unwrap().sample, 0);
        assert!(!metrics.contains_key("broken"));
    }

    #[test]
    fn aggregate_json_writes_integral_numbers_without_a_decimal() {
        let row = AggregateRow {
            category: ALL.to_owned(),
            platform: ALL.to_owned(),
            country: ALL.to_owned(),
            metric: "churn".to_owned(),
            projects: 10,
            p10: None,
            p25: 3.0,
            p50: 4.0,
            p75: 5.0,
            p90: Some(6.0),
        };
        assert_eq!(
            aggregate_json(&row),
            json!({"projects": 10, "p10": null, "p25": 3, "p50": 4, "p75": 5, "p90": 6})
        );
    }
}
