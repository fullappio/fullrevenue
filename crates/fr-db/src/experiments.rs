//! Offering experiments: the rows, the zod bodies, deterministic assignment, enrollments and the
//! experiment half of `resolveOfferings`.
//!
//! Sources, ported literally:
//! - `apps/server/src/routes/v2/experiments.ts`: `VariantIn`, `Fields`, `ExperimentIn`,
//!   `ExperimentUpdate`, `Reorder`, `Estimate`, `buildVariants`, `settle`, `variantsOf`, `byPriority`,
//!   the status transitions and `loadExperimentResults`' SQL;
//! - `apps/server/src/services/targeting.ts`: `variantsOf`, `byPriority`, `admits` and
//!   `resolveOfferings`' experiment half (the targeting half stays in [`crate::targeting`]);
//! - `packages/core/src/experiments/bucketing.ts`: `hash16`, `enrollBucket`, `variantIndex` and
//!   `assignVariant`;
//! - `apps/server/src/services/events.ts`: `recordRawEvent`'s `shape: "experiment"` row for
//!   `EXPERIMENT_ENROLLMENT`.
//!
//! The results engine itself (statistics, facts, guidance, series) is pure and lives in
//! `fr_api::experiments`; this module only loads and maps the ledger rows it reads.
//!
//! Known gaps versus the TypeScript, recorded in the block report: the enrollment event is queued
//! to the matching customer webhooks but not to partner integrations (their matcher lives in
//! `fr-api`), and a hand-written `variants` entry with missing members reads as empty strings
//! instead of `undefined`.

use std::collections::BTreeMap;

use crate::db::Row;
use chrono::{DateTime, Utc};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::audiences::{Rules, parse_rules, rules_match};
use crate::client::Client;
use crate::customers::{CustomerFullRow, ScanContext};
use crate::db::{Executor, Statement, Value as DbValue};
use crate::models::QueryError;
use crate::zod::{Issue, child, expected, index, unknown_keys, utf16_len};

// ---- The row --------------------------------------------------------------------------------

/// One `experiments` row, every column the API and the resolver read.
#[derive(Debug, Clone, PartialEq)]
pub struct ExperimentRow {
    pub id: String,
    pub project_id: String,
    pub name: String,
    pub status: String,
    pub kind: String,
    pub primary_metric: String,
    pub secondary_metrics: Value,
    pub notes: String,
    pub enrollment: String,
    pub track_paywall_views: bool,
    pub audience_id: Option<String>,
    pub audience_rules: Option<Value>,
    pub enrollment_percent: i32,
    pub variants: Value,
    pub priority: i32,
    pub offering_a: Option<String>,
    pub offering_b: Option<String>,
    pub started_at: Option<DateTime<Utc>>,
    pub paused_at: Option<DateTime<Utc>>,
    pub stopped_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: Option<DateTime<Utc>>,
}

const EXPERIMENT_COLUMNS: &str = "id, project_id, name, status, type, primary_metric, \
                                  secondary_metrics, notes, enrollment, track_paywall_views, \
                                  audience_id, audience_rules, enrollment_percent, variants, \
                                  priority, offering_a, offering_b, started_at, paused_at, \
                                  stopped_at, created_at, updated_at";

fn experiment_from_row(row: &Row) -> ExperimentRow {
    ExperimentRow {
        id: row.get("id"),
        project_id: row.get("project_id"),
        name: row.get("name"),
        status: row.get("status"),
        kind: row.get("type"),
        primary_metric: row.get("primary_metric"),
        secondary_metrics: row.get("secondary_metrics"),
        notes: row.get("notes"),
        enrollment: row.get("enrollment"),
        track_paywall_views: row.get("track_paywall_views"),
        audience_id: row.get("audience_id"),
        audience_rules: row.get("audience_rules"),
        enrollment_percent: row.get("enrollment_percent"),
        variants: row.get("variants"),
        priority: row.get("priority"),
        offering_a: row.get("offering_a"),
        offering_b: row.get("offering_b"),
        started_at: row.get("started_at"),
        paused_at: row.get("paused_at"),
        stopped_at: row.get("stopped_at"),
        created_at: row.get("created_at"),
        updated_at: row.get("updated_at"),
    }
}

/// `GET /v2/projects/{id}/experiments` rows, in no particular order (the route paginates by
/// `(created_at, id)` like `paginate`).
pub async fn list(client: &Client, project_id: &str) -> Result<Vec<ExperimentRow>, QueryError> {
    let rows = client
        .query(
            &format!("select {EXPERIMENT_COLUMNS} from experiments where project_id = $1"),
            &[&project_id],
        )
        .await?;
    Ok(rows.iter().map(experiment_from_row).collect())
}

/// The reorder answer: every experiment of the project in `priority` order (the TypeScript's
/// `orderBy(asc(priority))`).
pub async fn list_by_priority(
    client: &Client,
    project_id: &str,
) -> Result<Vec<ExperimentRow>, QueryError> {
    let rows = client
        .query(
            &format!(
                "select {EXPERIMENT_COLUMNS} from experiments where project_id = $1 \
                 order by priority"
            ),
            &[&project_id],
        )
        .await?;
    Ok(rows.iter().map(experiment_from_row).collect())
}

/// `offeringIds`: the project's offerings the SDK can serve (an archived one is not listed).
pub async fn active_offering_ids(
    client: &Client,
    project_id: &str,
) -> Result<std::collections::BTreeSet<String>, QueryError> {
    let rows = client
        .query(
            "select id from offerings where project_id = $1 and state = 'active'",
            &[&project_id],
        )
        .await?;
    Ok(rows.iter().map(|row| row.get("id")).collect())
}

/// `find`: the experiment of this project with this id.
pub async fn find(
    client: &Client,
    project_id: &str,
    experiment_id: &str,
) -> Result<Option<ExperimentRow>, QueryError> {
    let row = client
        .query_opt(
            &format!(
                "select {EXPERIMENT_COLUMNS} from experiments \
                 where project_id = $1 and id = $2 limit 1"
            ),
            &[&project_id, &experiment_id],
        )
        .await?;
    Ok(row.as_ref().map(experiment_from_row))
}

/// `coalesce(max(priority), 0) + 1`: a new experiment goes after every existing one.
pub async fn next_priority(client: &Client, project_id: &str) -> Result<i32, QueryError> {
    let row = client
        .query_one(
            "select (coalesce(max(priority), 0)::int + 1) as priority \
             from experiments where project_id = $1",
            &[&project_id],
        )
        .await?;
    Ok(row.get("priority"))
}

/// `db.insert(schema.experiments)`: every member the TypeScript names, so the column defaults
/// (`status` draft, the timestamps, revision-less rows) are the ones the API writes today.
pub struct NewExperiment<'a> {
    pub id: &'a str,
    pub project_id: &'a str,
    pub name: &'a str,
    pub kind: &'a str,
    pub primary_metric: &'a str,
    pub secondary_metrics: &'a Value,
    pub notes: &'a str,
    pub enrollment: &'a str,
    pub track_paywall_views: bool,
    pub audience_id: Option<&'a str>,
    pub audience_rules: Option<&'a Value>,
    pub enrollment_percent: i32,
    pub variants: &'a Value,
    pub offering_a: &'a str,
    pub offering_b: &'a str,
    pub priority: i32,
    pub created_at: DateTime<Utc>,
}

pub async fn insert(
    client: &Client,
    experiment: &NewExperiment<'_>,
) -> Result<ExperimentRow, QueryError> {
    let row = client
        .query_one(
            &format!(
                "insert into experiments \
                 (id, project_id, name, type, primary_metric, secondary_metrics, notes, enrollment, \
                  track_paywall_views, audience_id, audience_rules, enrollment_percent, variants, \
                  offering_a, offering_b, priority, created_at) \
                 values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, \
                         $16, $17) \
                 returning {EXPERIMENT_COLUMNS}"
            ),
            &[
                &experiment.id,
                &experiment.project_id,
                &experiment.name,
                &experiment.kind,
                &experiment.primary_metric,
                &experiment.secondary_metrics,
                &experiment.notes,
                &experiment.enrollment,
                &experiment.track_paywall_views,
                &experiment.audience_id,
                &experiment.audience_rules,
                &experiment.enrollment_percent,
                &experiment.variants,
                &experiment.offering_a,
                &experiment.offering_b,
                &experiment.priority,
                &experiment.created_at,
            ],
        )
        .await?;
    Ok(experiment_from_row(&row))
}

/// The members `POST …/experiments/{id}` writes; `None` leaves the column alone.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ExperimentUpdateValues<'a> {
    pub name: Option<&'a str>,
    pub kind: Option<&'a str>,
    pub primary_metric: Option<&'a str>,
    pub secondary_metrics: Option<&'a Value>,
    pub notes: Option<&'a str>,
    pub enrollment_percent: Option<i32>,
    pub enrollment: Option<&'a str>,
    pub track_paywall_views: Option<bool>,
    /// `Some` when an audience member was sent: the saved id and the inline rules are written
    /// together so setting one clears the other.
    pub audience: Option<(Option<&'a str>, Option<&'a Value>)>,
    /// `Some` replaces the variants and mirrors the first two into `offering_a`/`offering_b`.
    pub variants: Option<(&'a Value, &'a str, &'a str)>,
    pub updated_at: DateTime<Utc>,
}

/// `db.update(...).where(and(id, status = x.status))`: the row the request read must still have the
/// same status, so a start or stop that landed meanwhile is a 409 and never mixed with an edit.
pub async fn update(
    client: &Client,
    experiment_id: &str,
    values: &ExperimentUpdateValues<'_>,
    expected_status: &str,
) -> Result<Option<ExperimentRow>, QueryError> {
    let (audience_set, audience_id, audience_rules) = match &values.audience {
        None => (false, None, None),
        Some((id, rules)) => (true, *id, *rules),
    };
    let (variants, offering_a, offering_b) = match &values.variants {
        None => (None, None, None),
        Some((variants, a, b)) => (Some(*variants), Some(*a), Some(*b)),
    };
    let row = client
        .query_opt(
            &format!(
                "update experiments set \
                   name = coalesce($2::text, name), \
                   type = coalesce($3::text, type), \
                   primary_metric = coalesce($4::text, primary_metric), \
                   secondary_metrics = coalesce($5::jsonb, secondary_metrics), \
                   notes = coalesce($6::text, notes), \
                   enrollment_percent = coalesce($7::int, enrollment_percent), \
                   enrollment = coalesce($8::text, enrollment), \
                   track_paywall_views = coalesce($9::boolean, track_paywall_views), \
                   audience_id = case when $10 then $11::text else audience_id end, \
                   audience_rules = case when $10 then $12::jsonb else audience_rules end, \
                   variants = coalesce($13::jsonb, variants), \
                   offering_a = case when $13::jsonb is not null then $14::text else offering_a end, \
                   offering_b = case when $13::jsonb is not null then $15::text else offering_b end, \
                   updated_at = $16 \
                 where id = $1 and status = $17 \
                 returning {EXPERIMENT_COLUMNS}"
            ),
            &[
                &experiment_id,
                &values.name,
                &values.kind,
                &values.primary_metric,
                &values.secondary_metrics,
                &values.notes,
                &values.enrollment_percent,
                &values.enrollment,
                &values.track_paywall_views,
                &audience_set,
                &audience_id,
                &audience_rules,
                &variants,
                &offering_a,
                &offering_b,
                &values.updated_at,
                &expected_status,
            ],
        )
        .await?;
    Ok(row.as_ref().map(experiment_from_row))
}

pub async fn delete(client: &Client, experiment_id: &str) -> Result<(), QueryError> {
    client
        .execute("delete from experiments where id = $1", &[&experiment_id])
        .await?;
    Ok(())
}

/// `POST …/actions/reorder`: one `batch`, atomic like the TypeScript's transaction. The route has
/// already checked that the open experiments are listed once.
pub async fn reorder(
    client: &Client,
    project_id: &str,
    experiment_ids: &[String],
) -> Result<(), QueryError> {
    if experiment_ids.is_empty() {
        return Ok(());
    }
    let statements: Vec<Statement> = experiment_ids
        .iter()
        .enumerate()
        .map(|(index, id)| {
            Statement::new(
                "update experiments set priority = $2 where project_id = $1 and id = $3",
                [
                    DbValue::Text(project_id.to_owned()),
                    // `priority` is `integer` in the schema: bound as a 32-bit value.
                    DbValue::Int32(index as i32 + 1),
                    DbValue::Text(id.clone()),
                ],
            )
        })
        .collect();
    client.batch(&statements).await?;
    Ok(())
}

/// The status transition's members (`start` clears `paused_at`, `pause` stamps it, `stop` stamps
/// `stopped_at`); the handler decides which are true.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StatusChange {
    pub status: &'static str,
    pub start: bool,
    pub pause: bool,
    pub stop: bool,
}

/// `db.update(...).where(and(id, status = x.status)).returning()`.
pub async fn change_status(
    client: &Client,
    experiment_id: &str,
    change: StatusChange,
    expected_status: &str,
    now: DateTime<Utc>,
) -> Result<Option<ExperimentRow>, QueryError> {
    let row = client
        .query_opt(
            &format!(
                "update experiments set \
                   status = $2, \
                   started_at = case when $3 and started_at is null then $5 else started_at end, \
                   paused_at = case when $3 then null when $4 then $5 else paused_at end, \
                   stopped_at = case when $6 then $5 else stopped_at end, \
                   updated_at = $5 \
                 where id = $1 and status = $7 \
                 returning {EXPERIMENT_COLUMNS}"
            ),
            &[
                &experiment_id,
                &change.status,
                &change.start,
                &change.pause,
                &now,
                &change.stop,
                &expected_status,
            ],
        )
        .await?;
    Ok(row.as_ref().map(experiment_from_row))
}

/// `counts`: enrolled customers per experiment.
pub async fn enrollment_counts(
    client: &Client,
    experiment_ids: &[String],
) -> Result<BTreeMap<String, i64>, QueryError> {
    if experiment_ids.is_empty() {
        return Ok(BTreeMap::new());
    }
    let rows = client
        .query(
            "select experiment_id, count(*)::int as n from experiment_enrollments \
             where experiment_id = any($1) group by experiment_id",
            &[&experiment_ids],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| (row.get("experiment_id"), row.get::<_, i32>("n") as i64))
        .collect())
}

// ---- Variants -------------------------------------------------------------------------------

/// One arm of an experiment, as the resolver and the duplicate check read it.
#[derive(Debug, Clone, PartialEq)]
pub struct Variant {
    pub id: String,
    pub name: String,
    pub offering_id: String,
    /// Placement identifier → offering id (null shows no paywall), as stored.
    pub placements: BTreeMap<String, Value>,
}

/// `VARIANT_IDS`.
pub const VARIANT_IDS: [&str; 4] = ["a", "b", "c", "d"];

/// `MAX_VARIANTS`.
pub const MAX_VARIANTS: usize = 4;

/// `variantDefaultName`.
pub fn variant_default_name(id: &str) -> String {
    if id == "a" {
        "Control".to_owned()
    } else {
        format!("Treatment {}", id.to_uppercase())
    }
}

/// `PLACEMENT_ID.test(p)`: letters, digits, dots, dashes or underscores, up to 100.
pub fn placement_id(value: &str) -> bool {
    let mut units = 0;
    for unit in value.encode_utf16() {
        units += 1;
        let valid = matches!(unit, 0x30..=0x39 | 0x41..=0x5a | 0x61..=0x7a | 0x2e | 0x5f | 0x2d);
        if !valid {
            return false;
        }
    }
    (1..=100).contains(&units)
}

/// `variantsOf(e)`: the stored array when it has entries, else the pre-0031 `offering_a`/`offering_b`
/// pair. A malformed hand-written entry reads as empty members.
pub fn variants_of(experiment: &ExperimentRow) -> Vec<Variant> {
    let raw = experiment
        .variants
        .as_array()
        .filter(|variants| !variants.is_empty());
    match raw {
        Some(variants) => variants
            .iter()
            .map(|value| Variant {
                id: value
                    .get("id")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                name: value
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                offering_id: value
                    .get("offering_id")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                placements: variant_placements(value),
            })
            .collect(),
        None => vec![
            Variant {
                id: "a".to_owned(),
                name: variant_default_name("a"),
                offering_id: experiment.offering_a.clone().unwrap_or_default(),
                placements: BTreeMap::new(),
            },
            Variant {
                id: "b".to_owned(),
                name: variant_default_name("b"),
                offering_id: experiment.offering_b.clone().unwrap_or_default(),
                placements: BTreeMap::new(),
            },
        ],
    }
}

fn variant_placements(value: &Value) -> BTreeMap<String, Value> {
    match value.get("placements") {
        Some(Value::Object(entries)) => entries
            .iter()
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect(),
        _ => BTreeMap::new(),
    }
}

/// The API's `variants` member: the stored column when it has entries, else the fallback pair. The
/// stored JSON is echoed verbatim, exactly like `variantsOf` returning `e.variants`.
pub fn variants_json(experiment: &ExperimentRow) -> Value {
    if experiment
        .variants
        .as_array()
        .is_some_and(|variants| !variants.is_empty())
    {
        return experiment.variants.clone();
    }
    json!(
        variants_of(experiment)
            .iter()
            .map(|variant| {
                json!({
                    "id": variant.id,
                    "name": variant.name,
                    "offering_id": variant.offering_id,
                    "placements": variant.placements,
                })
            })
            .collect::<Vec<_>>()
    )
}

/// `variantSignature` without its sorting subtleties: two variants are the same arm when they serve
/// the same offering at every placement.
pub fn variant_signature(offering_id: &str, placements: &BTreeMap<String, Value>) -> String {
    let entries: Vec<(&String, &Value)> = placements.iter().collect();
    format!(
        "{}",
        json!([
            offering_id,
            entries
                .iter()
                .map(|(key, value)| json!([key, value]))
                .collect::<Vec<_>>()
        ])
    )
}

/// `byPriority`: priority 1 first (0, a row an older server wrote, goes last), then the earliest
/// started, then the earliest created, then the id.
pub fn by_priority(a: &ExperimentRow, b: &ExperimentRow) -> std::cmp::Ordering {
    fn rank(experiment: &ExperimentRow) -> i64 {
        if experiment.priority > 0 {
            i64::from(experiment.priority)
        } else {
            i64::MAX
        }
    }
    rank(a)
        .cmp(&rank(b))
        .then_with(|| started_ms(a).cmp(&started_ms(b)))
        .then_with(|| {
            a.created_at
                .timestamp_millis()
                .cmp(&b.created_at.timestamp_millis())
        })
        .then_with(|| a.id.cmp(&b.id))
}

fn started_ms(experiment: &ExperimentRow) -> i64 {
    experiment
        .started_at
        .map(|started| started.timestamp_millis())
        .unwrap_or(i64::MAX)
}

// ---- Deterministic assignment ---------------------------------------------------------------

/// The first two bytes of SHA-256(seed), 0..65535.
pub fn hash16(seed: &str) -> u16 {
    let digest = Sha256::digest(seed.as_bytes());
    (u16::from(digest[0]) << 8) | u16::from(digest[1])
}

/// The variant index for a 16-bit hash and `n` variants. When 100 splits evenly (2 or 4 variants)
/// the 0..99 bucket is cut into equal ranges; otherwise `u % n`.
pub fn variant_index(hash: u16, n: usize) -> usize {
    if n <= 1 {
        return 0;
    }
    let n32 = n as u32;
    if 100 % n32 == 0 {
        (u32::from(hash) % 100 / (100 / n32)) as usize
    } else {
        usize::from(hash) % n
    }
}

/// 0..99: whether the customer is inside the enrollment share.
pub fn enroll_bucket(experiment_id: &str, customer_id: &str) -> u32 {
    u32::from(hash16(&format!("{experiment_id}:enroll:{customer_id}"))) % 100
}

/// The variant id a customer is assigned to (`variantIds[variantIndex(...)]`).
pub fn assign_variant(experiment_id: &str, customer_id: &str, variant_ids: &[String]) -> String {
    let hash = hash16(&format!("{experiment_id}:variant:{customer_id}"));
    variant_ids[variant_index(hash, variant_ids.len())].clone()
}

// ---- Resolving offerings --------------------------------------------------------------------

/// The rule that answered, for the SDK's `targeting` field.
pub use crate::targeting::RuleRef;

/// What `resolveOfferings` decides for one request.
#[derive(Debug, Clone, PartialEq)]
pub struct Resolution {
    pub current_offering_id: Option<String>,
    pub placements: BTreeMap<String, Value>,
    pub rule: Option<RuleRef>,
    pub experiment: Option<ExperimentRef>,
    /// The EXPERIMENT_ENROLLMENT event this resolution recorded (already queued to the webhooks):
    /// the caller queues it to partner integrations, whose catalog lives in `fr-api`.
    pub enrollment_event: Option<RecordedEnrollment>,
}

/// An EXPERIMENT_ENROLLMENT row as `queueDeliveries` receives it.
#[derive(Debug, Clone, PartialEq)]
pub struct RecordedEnrollment {
    pub event_id: String,
    /// `sandbox` or `production`.
    pub environment: &'static str,
    pub event: Map<String, Value>,
}

/// The experiment the customer holds or just joined, for `Resolution.experiment`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExperimentRef {
    pub id: String,
    pub variant: String,
    pub variant_name: String,
    pub offering_id: String,
}

/// `resolveOfferings`'s options: `enroll: false` previews the variant without enrolling, and the
/// enrollment event records the app user id the request came with.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ResolveOptions<'a> {
    pub enroll: bool,
    pub app_user_id: Option<&'a str>,
    pub sandbox: bool,
}

/// `admits`: the enrollment mode, then the audience (saved or inline), then the share.
pub fn admits(experiment: &ExperimentRow, customer: &CustomerFullRow, in_audience: bool) -> bool {
    if experiment.enrollment == "new"
        && experiment
            .started_at
            .is_none_or(|started| customer.first_seen < started)
    {
        return false;
    }
    in_audience
        && enroll_bucket(&experiment.id, &customer.id) < experiment.enrollment_percent as u32
}

/// The running and paused experiments of the project, in enrollment order (`byPriority`).
pub async fn live_experiments(
    client: &Client,
    project_id: &str,
) -> Result<Vec<ExperimentRow>, QueryError> {
    let rows = client
        .query(
            &format!(
                "select {EXPERIMENT_COLUMNS} from experiments \
                 where project_id = $1 and status in ('running', 'paused')"
            ),
            &[&project_id],
        )
        .await?;
    let mut out: Vec<ExperimentRow> = rows.iter().map(experiment_from_row).collect();
    out.sort_by(by_priority);
    Ok(out)
}

/// `resolveOfferings`: the first live targeting rule wins, then the experiment the customer is in
/// (running or paused), then a running experiment that enrolls them now; a variant's offering and
/// placements overlay the rule's. Enrolling records `EXPERIMENT_ENROLLMENT` once.
pub async fn resolve_offerings(
    client: &Client,
    project_id: &str,
    customer: Option<&CustomerFullRow>,
    context: &ScanContext,
    now: DateTime<Utc>,
    default_offering_id: Option<String>,
    options: &ResolveOptions<'_>,
) -> Result<Resolution, QueryError> {
    let rule =
        crate::targeting::resolve_offerings(client, project_id, context, now, default_offering_id)
            .await?;
    let mut out = Resolution {
        current_offering_id: rule.current_offering_id,
        placements: rule.placements,
        rule: rule.rule,
        experiment: None,
        enrollment_event: None,
    };
    let experiments = live_experiments(client, project_id).await?;
    let Some(customer) = customer else {
        return Ok(out);
    };
    if experiments.is_empty() {
        return Ok(out);
    }

    let audience_ids: Vec<String> = {
        let mut ids: Vec<String> = Vec::new();
        for experiment in &experiments {
            if let Some(id) = &experiment.audience_id
                && !ids.contains(id)
            {
                ids.push(id.clone());
            }
        }
        ids
    };
    let audiences = crate::audiences::rules_by_ids(client, &audience_ids).await?;
    let now_ms = now.timestamp_millis();
    let in_audience = |id: Option<&str>| -> Result<bool, QueryError> {
        let Some(id) = id else {
            return Ok(true);
        };
        let Some(stored) = audiences.get(id) else {
            return Ok(false);
        };
        let rules = parse_rules(stored).map_err(|issue| QueryError::Unrepresentable {
            table: "audiences",
            column: "rules",
            value: format!("{}: {}", id, issue.message),
        })?;
        Ok(rules_match(context, &rules, now_ms))
    };
    let in_experiment_audience = |experiment: &ExperimentRow| -> Result<bool, QueryError> {
        match &experiment.audience_rules {
            Some(rules) => {
                let parsed = parse_rules(rules).map_err(|issue| QueryError::Unrepresentable {
                    table: "experiments",
                    column: "audience_rules",
                    value: format!("{}: {}", experiment.id, issue.message),
                })?;
                Ok(rules_match(context, &parsed, now_ms))
            }
            None => in_audience(experiment.audience_id.as_deref()),
        }
    };

    let ids: Vec<String> = experiments
        .iter()
        .map(|experiment| experiment.id.clone())
        .collect();
    let held = enrollments_for_customer(client, &customer.id, &ids).await?;
    let chosen = match experiments
        .iter()
        .find(|experiment| held.iter().any(|(id, _)| id == &experiment.id))
    {
        Some(experiment) => Some((
            experiment,
            held.iter()
                .find(|(id, _)| id == &experiment.id)
                .map(|(_, variant)| variant.clone())
                .unwrap_or_default(),
            false,
        )),
        None => {
            let mut chosen = None;
            for experiment in &experiments {
                if experiment.status != "running" {
                    continue;
                }
                if !admits(experiment, customer, in_experiment_audience(experiment)?) {
                    continue;
                }
                let variants = variants_of(experiment);
                let variant_ids: Vec<String> =
                    variants.iter().map(|variant| variant.id.clone()).collect();
                let variant = assign_variant(&experiment.id, &customer.id, &variant_ids);
                chosen = Some((experiment, variant, true));
                break;
            }
            chosen
        }
    };
    let Some((experiment, variant_id, is_new)) = chosen else {
        return Ok(out);
    };
    let variants = variants_of(experiment);
    let variant = variants
        .iter()
        .find(|variant| variant.id == variant_id)
        .or_else(|| variants.first());
    let Some(variant) = variant else {
        return Ok(out);
    };
    out.current_offering_id = Some(variant.offering_id.clone());
    for (placement, value) in &variant.placements {
        out.placements.insert(placement.clone(), value.clone());
    }
    out.experiment = Some(ExperimentRef {
        id: experiment.id.clone(),
        variant: variant_id.clone(),
        variant_name: variant.name.clone(),
        offering_id: variant.offering_id.clone(),
    });
    if is_new && options.enroll {
        out.enrollment_event = enroll(
            client,
            project_id,
            experiment,
            &customer.id,
            &variant_id,
            &variant.offering_id,
            now,
            options,
        )
        .await?;
    }
    Ok(out)
}

/// `experimentEnrollments` for one customer in these experiments: `(experiment_id, variant)`.
pub async fn enrollments_for_customer(
    client: &Client,
    customer_id: &str,
    experiment_ids: &[String],
) -> Result<Vec<(String, String)>, QueryError> {
    if experiment_ids.is_empty() {
        return Ok(Vec::new());
    }
    let rows = client
        .query(
            "select experiment_id, variant from experiment_enrollments \
             where customer_id = $1 and experiment_id = any($2)",
            &[&customer_id, &experiment_ids],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| (row.get("experiment_id"), row.get("variant")))
        .collect())
}

/// The insert (`onConflictDoNothing`) and, when it landed, the `EXPERIMENT_ENROLLMENT` event.
#[allow(clippy::too_many_arguments)]
async fn enroll(
    client: &Client,
    project_id: &str,
    experiment: &ExperimentRow,
    customer_id: &str,
    variant: &str,
    offering_id: &str,
    now: DateTime<Utc>,
    options: &ResolveOptions<'_>,
) -> Result<Option<RecordedEnrollment>, QueryError> {
    let inserted = client
        .query_opt(
            "insert into experiment_enrollments (experiment_id, customer_id, variant, enrolled_at, \
             is_sandbox) values ($1, $2, $3, $4, $5) on conflict do nothing returning customer_id",
            &[
                &experiment.id,
                &customer_id,
                &variant,
                &now,
                &options.sandbox,
            ],
        )
        .await?;
    if inserted.is_none() {
        return Ok(None);
    }
    let lookup_key = client
        .query_opt(
            "select lookup_key from offerings where id = $1",
            &[&offering_id],
        )
        .await?
        .map(|row| row.get::<_, String>("lookup_key"));
    let aliases: Vec<String> = client
        .query(
            "select app_user_id from customer_aliases where customer_id = $1",
            &[&customer_id],
        )
        .await?
        .iter()
        .map(|row| row.get("app_user_id"))
        .collect();
    let app_user_id = options.app_user_id.map(str::to_owned).unwrap_or_default();
    let event_id = crate::purchases::new_event_id(client).await?;
    // `shape: "experiment"`: no `app_id`, no `subscriber_attributes`, the enrollment fields in the
    // order `recordRawEvent` lays them out.
    let event = json!({
        "event_timestamp_ms": now.timestamp_millis(),
        "app_user_id": app_user_id,
        "aliases": aliases,
        "original_app_user_id": client
            .query_opt(
                "select original_app_user_id from customers where id = $1",
                &[&customer_id],
            )
            .await?
            .map(|row| row.get::<_, String>("original_app_user_id")),
        "experiment_id": experiment.id,
        "experiment_variant": variant,
        "offering_id": lookup_key,
        "experiment_enrolled_at_ms": now.timestamp_millis(),
        "type": "EXPERIMENT_ENROLLMENT",
        "id": event_id,
    });
    let created_at = crate::purchases::event_created_at(client, customer_id, now).await?;
    let environment = if options.sandbox {
        "sandbox"
    } else {
        "production"
    };
    crate::purchases::insert_event(
        client,
        &crate::purchases::EventValues {
            id: event_id.clone(),
            project_id: project_id.to_owned(),
            customer_id: customer_id.to_owned(),
            event_type: "EXPERIMENT_ENROLLMENT".to_owned(),
            environment: environment.to_owned(),
            app_id: None,
            payload: json!({ "api_version": "1.0", "event": event.clone() }),
            event_timestamp_ms: now.timestamp_millis(),
            created_at,
        },
    )
    .await?;
    // `recordRawEvent` → `queueDeliveries`: the matching customer webhooks here; partner
    // integrations live in `fr-api` (their catalog decides what each kind sends), which queues the
    // returned event.
    crate::webhooks::queue_event_deliveries(
        client,
        &crate::webhooks::EventToQueue {
            project_id,
            event_id: &event_id,
            event_type: "EXPERIMENT_ENROLLMENT",
            environment,
            app_id: None,
            now,
        },
    )
    .await?;
    Ok(Some(RecordedEnrollment {
        event_id,
        environment,
        event: match event {
            Value::Object(map) => map,
            _ => Map::new(),
        },
    }))
}

// ---- Parsing the API's bodies ---------------------------------------------------------------

/// `VariantIn`.
#[derive(Debug, Clone, PartialEq)]
pub struct VariantIn {
    pub id: Option<String>,
    pub name: Option<String>,
    pub offering_id: String,
    /// Placement identifier → offering id or null, in the body's order.
    pub placements: Option<BTreeMap<String, Value>>,
}

/// `VariantIn` and the members `Fields` shares, in zod's declared order (`name`, `type`,
/// `primary_metric`, `secondary_metrics`, `notes`, `enrollment`, `track_paywall_views`,
/// `audience_id`, `audience_rules`, `enrollment_percent`, `variants`, `offering_a`, `offering_b`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ExperimentPatch {
    pub name: Option<String>,
    pub kind: Option<String>,
    pub primary_metric: Option<String>,
    pub secondary_metrics: Option<Vec<String>>,
    pub notes: Option<String>,
    pub enrollment: Option<String>,
    pub track_paywall_views: Option<bool>,
    pub audience_id: Option<Option<String>>,
    pub audience_rules: Option<Option<Rules>>,
    pub enrollment_percent: Option<i32>,
    pub variants: Option<Vec<VariantIn>>,
    pub offering_a: Option<String>,
    pub offering_b: Option<String>,
}

/// `ExperimentIn`: `name` required, every other member optional.
#[derive(Debug, Clone, PartialEq)]
pub struct NewExperimentBody {
    pub name: String,
    pub patch: ExperimentPatch,
}

const KINDS: [&str; 7] = [
    "introductory_offer",
    "free_trial_offer",
    "paywall_design",
    "price_point",
    "subscription_duration",
    "subscription_ordering",
    "other",
];

const METRICS: [&str; 18] = [
    "initial_conversion_rate",
    "initial_conversions",
    "trials_started",
    "trials_completed",
    "trials_converted",
    "trial_conversion_rate",
    "paid_customers",
    "conversion_to_paying",
    "active_subscribers",
    "churned_subscribers",
    "refunded_customers",
    "refund_rate",
    "realized_ltv",
    "realized_ltv_per_customer",
    "realized_ltv_per_paying_customer",
    "mrr",
    "mrr_per_customer",
    "mrr_per_paying_customer",
];

const PRIMARY_METRICS: [&str; 8] = [
    "initial_conversion_rate",
    "trial_conversion_rate",
    "conversion_to_paying",
    "refund_rate",
    "realized_ltv_per_customer",
    "realized_ltv_per_paying_customer",
    "mrr_per_customer",
    "mrr_per_paying_customer",
];

const FIELDS: [&str; 13] = [
    "name",
    "type",
    "primary_metric",
    "secondary_metrics",
    "notes",
    "enrollment",
    "track_paywall_views",
    "audience_id",
    "audience_rules",
    "enrollment_percent",
    "variants",
    "offering_a",
    "offering_b",
];

fn parse_patch(object: &Map<String, Value>, required_name: bool) -> Result<ExperimentPatch, Issue> {
    let name = trimmed_string_field(object, "name", "", 256, required_name)?;
    let kind = enum_field(object, "type", "", &KINDS)?;
    let primary_metric = enum_field(object, "primary_metric", "", &PRIMARY_METRICS)?;
    let secondary_metrics = metric_list(object)?;
    let notes = string_field_max(object, "notes", "", 20_000)?;
    let enrollment = enum_field(object, "enrollment", "", &["new", "new_and_existing"])?;
    let track_paywall_views = boolean_field(object, "track_paywall_views")?;
    let audience_id = nullable_string(object, "audience_id")?;
    let audience_rules = nullable_rules(object)?;
    let enrollment_percent = int_field(object, "enrollment_percent", "", 1, 100)?;
    let variants = variant_list(object)?;
    let offering_a = string_field(object, "offering_a", "", 1, false)?;
    let offering_b = string_field(object, "offering_b", "", 1, false)?;
    Ok(ExperimentPatch {
        name,
        kind,
        primary_metric,
        secondary_metrics,
        notes,
        enrollment,
        track_paywall_views,
        audience_id,
        audience_rules,
        enrollment_percent,
        variants,
        offering_a,
        offering_b,
    })
}

/// `ExperimentIn.safeParse`.
pub fn parse_experiment_create(value: &Value) -> Result<NewExperimentBody, Issue> {
    let Value::Object(object) = value else {
        return Err(expected(value, "object", ""));
    };
    let patch = parse_patch(object, true)?;
    if let Some(issue) = unknown_keys(object, &FIELDS, "") {
        return Err(issue);
    }
    Ok(NewExperimentBody {
        name: patch.name.clone().unwrap_or_default(),
        patch,
    })
}

/// `ExperimentUpdate.safeParse`: `Fields.partial()`.
pub fn parse_experiment_update(value: &Value) -> Result<ExperimentPatch, Issue> {
    let Value::Object(object) = value else {
        return Err(expected(value, "object", ""));
    };
    let patch = parse_patch(object, false)?;
    if let Some(issue) = unknown_keys(object, &FIELDS, "") {
        return Err(issue);
    }
    Ok(patch)
}

/// `z.string().trim().min(1).max(max)` (`name`).
fn trimmed_string_field(
    object: &Map<String, Value>,
    key: &str,
    path: &str,
    max: usize,
    required: bool,
) -> Result<Option<String>, Issue> {
    let at = child(path, key);
    let Some(value) = object.get(key) else {
        return if required {
            Err(Issue::new(&at, "Required"))
        } else {
            Ok(None)
        };
    };
    let Value::String(text) = value else {
        return Err(expected(value, "string", &at));
    };
    let text = text.trim();
    if utf16_len(text) < 1 {
        return Err(Issue::dirty(
            &at,
            "String must contain at least 1 character(s)",
        ));
    }
    if utf16_len(text) > max {
        return Err(Issue::dirty(
            &at,
            format!("String must contain at most {max} character(s)"),
        ));
    }
    Ok(Some(text.to_owned()))
}

/// `z.string().min(min)` (`offering_id`, `offering_a`, `offering_b`), no trimming.
fn string_field(
    object: &Map<String, Value>,
    key: &str,
    path: &str,
    min: usize,
    required: bool,
) -> Result<Option<String>, Issue> {
    let at = child(path, key);
    let Some(value) = object.get(key) else {
        return if required {
            Err(Issue::new(&at, "Required"))
        } else {
            Ok(None)
        };
    };
    let Value::String(text) = value else {
        return Err(expected(value, "string", &at));
    };
    if utf16_len(text) < min {
        return Err(Issue::dirty(
            &at,
            format!("String must contain at least {min} character(s)"),
        ));
    }
    Ok(Some(text.clone()))
}

/// `z.string().max(n)` without trimming or a minimum.
fn string_field_max(
    object: &Map<String, Value>,
    key: &str,
    path: &str,
    max: usize,
) -> Result<Option<String>, Issue> {
    let at = child(path, key);
    let Some(value) = object.get(key) else {
        return Ok(None);
    };
    let Value::String(text) = value else {
        return Err(expected(value, "string", &at));
    };
    if utf16_len(text) > max {
        return Err(Issue::dirty(
            &at,
            format!("String must contain at most {max} character(s)"),
        ));
    }
    Ok(Some(text.clone()))
}

/// `z.enum(values).optional()`.
fn enum_field(
    object: &Map<String, Value>,
    key: &str,
    path: &str,
    values: &[&str],
) -> Result<Option<String>, Issue> {
    let at = child(path, key);
    let Some(value) = object.get(key) else {
        return Ok(None);
    };
    let expected_list = values
        .iter()
        .map(|value| format!("'{value}'"))
        .collect::<Vec<_>>()
        .join(" | ");
    match value {
        Value::String(text) if values.contains(&text.as_str()) => Ok(Some(text.clone())),
        Value::String(text) => Err(Issue::dirty(
            &at,
            format!("Invalid enum value. Expected {expected_list}, received '{text}'"),
        )),
        other => Err(Issue::new(
            &at,
            format!(
                "Expected {expected_list}, received {}",
                crate::zod::zod_type(other)
            ),
        )),
    }
}

/// `z.boolean().optional()`.
fn boolean_field(object: &Map<String, Value>, key: &str) -> Result<Option<bool>, Issue> {
    let Some(value) = object.get(key) else {
        return Ok(None);
    };
    match value {
        Value::Bool(value) => Ok(Some(*value)),
        other => Err(expected(other, "boolean", key)),
    }
}

/// `z.string().nullable().optional()`.
fn nullable_string(
    object: &Map<String, Value>,
    key: &str,
) -> Result<Option<Option<String>>, Issue> {
    let Some(value) = object.get(key) else {
        return Ok(None);
    };
    match value {
        Value::Null => Ok(Some(None)),
        Value::String(text) if text.is_empty() => Err(Issue::dirty(
            key,
            "String must contain at least 1 character(s)",
        )),
        Value::String(text) => Ok(Some(Some(text.clone()))),
        other => Err(expected(other, "string", key)),
    }
}

/// `RulesIn.nullable().optional()`, parsed into the evaluator's rules.
fn nullable_rules(object: &Map<String, Value>) -> Result<Option<Option<Rules>>, Issue> {
    let Some(value) = object.get("audience_rules") else {
        return Ok(None);
    };
    if value.is_null() {
        return Ok(Some(None));
    }
    let rules = parse_rules(value).map_err(|issue| issue.nested("audience_rules"))?;
    Ok(Some(Some(rules)))
}

/// `z.number().int().min(min).max(max).optional()`.
fn int_field(
    object: &Map<String, Value>,
    key: &str,
    path: &str,
    min: i64,
    max: i64,
) -> Result<Option<i32>, Issue> {
    let at = child(path, key);
    let Some(value) = object.get(key) else {
        return Ok(None);
    };
    let Some(number) = value.as_f64() else {
        return Err(expected(value, "number", &at));
    };
    if number.fract() != 0.0 {
        return Err(Issue::new(&at, "Expected integer, received float"));
    }
    if number < min as f64 {
        return Err(Issue::dirty(
            &at,
            format!("Number must be greater than or equal to {min}"),
        ));
    }
    if number > max as f64 {
        return Err(Issue::dirty(
            &at,
            format!("Number must be less than or equal to {max}"),
        ));
    }
    Ok(Some(number as i32))
}

/// `z.array(z.enum(METRIC_IDS)).max(12).optional()`.
fn metric_list(object: &Map<String, Value>) -> Result<Option<Vec<String>>, Issue> {
    let Some(value) = object.get("secondary_metrics") else {
        return Ok(None);
    };
    let Value::Array(values) = value else {
        return Err(expected(value, "array", "secondary_metrics"));
    };
    let mut out = Vec::with_capacity(values.len());
    for (position, value) in values.iter().enumerate() {
        let at = index("secondary_metrics", position);
        match value {
            Value::String(text) if METRICS.contains(&text.as_str()) => out.push(text.clone()),
            Value::String(text) => {
                let expected_list = METRICS
                    .iter()
                    .map(|metric| format!("'{metric}'"))
                    .collect::<Vec<_>>()
                    .join(" | ");
                return Err(Issue::dirty(
                    &at,
                    format!("Invalid enum value. Expected {expected_list}, received '{text}'"),
                ));
            }
            other => {
                let expected_list = METRICS
                    .iter()
                    .map(|metric| format!("'{metric}'"))
                    .collect::<Vec<_>>()
                    .join(" | ");
                return Err(Issue::new(
                    &at,
                    format!(
                        "Expected {expected_list}, received {}",
                        crate::zod::zod_type(other)
                    ),
                ));
            }
        }
    }
    if out.len() > 12 {
        return Err(Issue::dirty(
            "secondary_metrics",
            "Array must contain at most 12 element(s)",
        ));
    }
    Ok(Some(out))
}

/// `z.array(VariantIn).min(2).max(4).optional()`.
fn variant_list(object: &Map<String, Value>) -> Result<Option<Vec<VariantIn>>, Issue> {
    let Some(value) = object.get("variants") else {
        return Ok(None);
    };
    let Value::Array(values) = value else {
        return Err(expected(value, "array", "variants"));
    };
    let mut out = Vec::with_capacity(values.len());
    for (position, value) in values.iter().enumerate() {
        out.push(parse_variant(value, &index("variants", position))?);
    }
    if out.len() < 2 {
        return Err(Issue::dirty(
            "variants",
            "Array must contain at least 2 element(s)",
        ));
    }
    if out.len() > MAX_VARIANTS {
        return Err(Issue::dirty(
            "variants",
            format!("Array must contain at most {MAX_VARIANTS} element(s)"),
        ));
    }
    Ok(Some(out))
}

/// `VariantIn`: `id`, `name`, `offering_id`, `placements`, then its strict unknown keys.
fn parse_variant(value: &Value, at: &str) -> Result<VariantIn, Issue> {
    let Value::Object(object) = value else {
        return Err(expected(value, "object", at));
    };
    let id = enum_field(object, "id", at, &VARIANT_IDS)?;
    let name = trimmed_string_field(object, "name", at, 100, false)?;
    let offering_id = string_field(object, "offering_id", at, 1, true)?.unwrap_or_default();
    let placements = variant_placements_in(object, at)?;
    if let Some(issue) = unknown_keys(object, &["id", "name", "offering_id", "placements"], at) {
        return Err(issue);
    }
    Ok(VariantIn {
        id,
        name,
        offering_id,
        placements,
    })
}

/// `z.record(z.string(), z.string().min(1).nullable()).optional()`.
fn variant_placements_in(
    object: &Map<String, Value>,
    at: &str,
) -> Result<Option<BTreeMap<String, Value>>, Issue> {
    let path = child(at, "placements");
    let Some(value) = object.get("placements") else {
        return Ok(None);
    };
    let Value::Object(entries) = value else {
        return Err(expected(value, "object", &path));
    };
    let mut out = BTreeMap::new();
    for (key, value) in entries {
        match value {
            Value::Null => {
                out.insert(key.clone(), Value::Null);
            }
            Value::String(text) if text.is_empty() => {
                return Err(Issue::dirty(
                    &child(&path, key),
                    "String must contain at least 1 character(s)",
                ));
            }
            Value::String(_) => {
                out.insert(key.clone(), value.clone());
            }
            other => return Err(expected(other, "string", &child(&path, key))),
        }
    }
    Ok(Some(out))
}

/// `Reorder`.
pub fn parse_reorder(value: &Value) -> Result<Vec<String>, Issue> {
    let Value::Object(object) = value else {
        return Err(expected(value, "object", ""));
    };
    let Some(value) = object.get("experiment_ids") else {
        return Err(Issue::new("experiment_ids", "Required"));
    };
    let Value::Array(values) = value else {
        return Err(expected(value, "array", "experiment_ids"));
    };
    let mut out = Vec::with_capacity(values.len());
    for (position, value) in values.iter().enumerate() {
        match value {
            Value::String(text) if text.is_empty() => {
                return Err(Issue::dirty(
                    &index("experiment_ids", position),
                    "String must contain at least 1 character(s)",
                ));
            }
            Value::String(text) => out.push(text.clone()),
            other => {
                return Err(expected(
                    other,
                    "string",
                    &index("experiment_ids", position),
                ));
            }
        }
    }
    if out.is_empty() {
        return Err(Issue::dirty(
            "experiment_ids",
            "Array must contain at least 1 element(s)",
        ));
    }
    if out.len() > 500 {
        return Err(Issue::dirty(
            "experiment_ids",
            "Array must contain at most 500 element(s)",
        ));
    }
    if let Some(issue) = unknown_keys(object, &["experiment_ids"], "") {
        return Err(issue);
    }
    Ok(out)
}

/// `Estimate`: every member optional, strict.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct EstimateBody {
    pub audience_id: Option<Option<String>>,
    pub audience_rules: Option<Option<Rules>>,
    pub enrollment: Option<String>,
    pub enrollment_percent: Option<i32>,
    pub variant_count: Option<i32>,
}

/// `Estimate.safeParse`.
pub fn parse_estimate(value: &Value) -> Result<EstimateBody, Issue> {
    let Value::Object(object) = value else {
        return Err(expected(value, "object", ""));
    };
    let audience_id = nullable_string(object, "audience_id")?;
    let audience_rules = nullable_rules(object)?;
    let enrollment = enum_field(object, "enrollment", "", &["new", "new_and_existing"])?;
    let enrollment_percent = int_field(object, "enrollment_percent", "", 1, 100)?;
    let variant_count = int_field(object, "variant_count", "", 2, 4)?;
    if let Some(issue) = unknown_keys(
        object,
        &[
            "audience_id",
            "audience_rules",
            "enrollment",
            "enrollment_percent",
            "variant_count",
        ],
        "",
    ) {
        return Err(issue);
    }
    Ok(EstimateBody {
        audience_id,
        audience_rules,
        enrollment,
        enrollment_percent,
        variant_count,
    })
}

// ---- Results data ---------------------------------------------------------------------------

/// One enrollment `loadExperimentResults` reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResultsEnrollment {
    pub customer_id: String,
    pub variant: String,
    pub enrolled_at_ms: i64,
}

/// The enrolled customers' stored fields the filters read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResultsCustomer {
    pub id: String,
    pub platform: Option<String>,
    pub country: Option<String>,
}

/// One `transactions` row mapped the way `loadExperimentResults` maps it.
#[derive(Debug, Clone, PartialEq)]
pub struct ResultsTx {
    pub id: String,
    pub customer_id: String,
    pub app_id: Option<String>,
    pub store: String,
    pub store_transaction_id: String,
    pub product_id: String,
    pub kind: String,
    pub at: i64,
    pub expires_at: Option<i64>,
    pub usd: f64,
    pub country: Option<String>,
}

/// One `subscriptions` row (`subStates` in `loadExperimentResults`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResultsSubState {
    pub customer_id: String,
    pub store: String,
    pub app_id: Option<String>,
    pub product_id: String,
    pub expires_at: Option<i64>,
    pub auto_renew: bool,
    pub billing_issue: bool,
    pub grace_until: Option<i64>,
    pub family_shared: bool,
    pub offering: Option<String>,
    pub cancel_survey_reason: Option<String>,
    pub unsubscribe_at: Option<i64>,
}

/// One `BILLING_ISSUE` event (`lifecycle` in `loadExperimentResults`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResultsLifecycle {
    pub customer_id: String,
    pub store: String,
    pub product_id: String,
    pub at: i64,
}

/// One paywall impression of an enrolled customer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResultsPaywallView {
    pub customer_id: String,
    pub at: i64,
}

/// `products` rows the charts read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResultsProduct {
    pub app_id: Option<String>,
    pub store_identifier: String,
    pub kind: String,
    pub duration: Option<String>,
}

/// Everything `loadExperimentResults` loads for one environment.
#[derive(Debug, Clone, PartialEq)]
pub struct ResultsData {
    pub enrollments: Vec<ResultsEnrollment>,
    pub enrolled_by_variant: BTreeMap<String, i64>,
    pub enrolled_total: i64,
    pub sampled: bool,
    pub customers: Vec<ResultsCustomer>,
    pub txs: Vec<ResultsTx>,
    pub products: Vec<ResultsProduct>,
    pub sub_states: Vec<ResultsSubState>,
    pub lifecycle: Vec<ResultsLifecycle>,
    pub paywall_views: Vec<ResultsPaywallView>,
}

/// The most enrolled customers one results request reads (`RESULTS_SAMPLE`).
pub const RESULTS_SAMPLE: i64 = 25_000;

/// `loadExperimentResults`'s reads: one environment, production leaving test-device enrollments out.
pub async fn results_data(
    client: &Client,
    experiment: &ExperimentRow,
    environment: &str,
    paywall_asked: bool,
) -> Result<ResultsData, QueryError> {
    let sandbox = environment == "sandbox";
    let who = if sandbox {
        "experiment_id = $1".to_owned()
    } else {
        "experiment_id = $1 and is_sandbox = false".to_owned()
    };
    let grouped = client
        .query(
            &format!(
                "select variant, count(*)::int as n from experiment_enrollments \
                 where {who} group by variant"
            ),
            &[&experiment.id],
        )
        .await?;
    let enrolled_by_variant: BTreeMap<String, i64> = grouped
        .iter()
        .map(|row| (row.get("variant"), row.get::<_, i32>("n") as i64))
        .collect();
    let enrolled_total: i64 = enrolled_by_variant.values().sum();
    let sampled = enrolled_total > RESULTS_SAMPLE;
    let enrollment_rows = if sampled {
        client
            .query(
                &format!(
                    "select customer_id, variant, enrolled_at \
                     from experiment_enrollments where {who} \
                     order by customer_id limit $2"
                ),
                &[&experiment.id, &RESULTS_SAMPLE],
            )
            .await?
    } else {
        client
            .query(
                &format!(
                    "select customer_id, variant, enrolled_at \
                     from experiment_enrollments where {who}"
                ),
                &[&experiment.id],
            )
            .await?
    };
    let enrollments: Vec<ResultsEnrollment> = enrollment_rows
        .iter()
        .map(|row| ResultsEnrollment {
            customer_id: row.get("customer_id"),
            variant: row.get("variant"),
            enrolled_at_ms: row
                .get::<_, DateTime<Utc>>("enrolled_at")
                .timestamp_millis(),
        })
        .collect();
    let ids: Vec<String> = enrollments
        .iter()
        .map(|enrollment| enrollment.customer_id.clone())
        .collect();

    let mut customers = Vec::new();
    let mut txs = Vec::new();
    let mut sub_states = Vec::new();
    let mut paywall_views: Vec<ResultsPaywallView> = Vec::new();
    let mut lifecycle = Vec::new();
    let load_views = experiment.track_paywall_views || paywall_asked;
    const CHUNK: usize = 500;
    for chunk in ids.chunks(CHUNK) {
        let part = chunk.to_vec();
        let rows = client
            .query(
                "select id, last_seen_platform, last_seen_country from customers \
                 where id = any($1)",
                &[&part],
            )
            .await?;
        for row in &rows {
            customers.push(ResultsCustomer {
                id: row.get("id"),
                platform: row.get("last_seen_platform"),
                country: row.get("last_seen_country"),
            });
        }
        let rows = client
            .query(
                "select id, customer_id, app_id, store, store_transaction_id, product_identifier, \
                   kind, purchased_at, expires_at, revenue_usd, country_code from transactions \
                 where customer_id = any($1) and is_sandbox = $2",
                &[&part, &sandbox],
            )
            .await?;
        for row in &rows {
            txs.push(ResultsTx {
                id: row.get("id"),
                customer_id: row.get("customer_id"),
                app_id: row.get("app_id"),
                store: row.get("store"),
                store_transaction_id: row.get("store_transaction_id"),
                product_id: row.get("product_identifier"),
                kind: row.get("kind"),
                at: row
                    .get::<_, DateTime<Utc>>("purchased_at")
                    .timestamp_millis(),
                expires_at: row
                    .get::<_, Option<DateTime<Utc>>>("expires_at")
                    .map(|date| date.timestamp_millis()),
                usd: row.get("revenue_usd"),
                country: row.get("country_code"),
            });
        }
        let rows = client
            .query(
                "select customer_id, store, app_id, product_identifier, expires_date, \
                   unsubscribe_detected_at, billing_issues_detected_at, grace_period_expires_date, \
                   ownership_type, presented_offering_id, cancel_survey_reason \
                 from subscriptions where customer_id = any($1) and is_sandbox = $2",
                &[&part, &sandbox],
            )
            .await?;
        for row in &rows {
            sub_states.push(ResultsSubState {
                customer_id: row.get("customer_id"),
                store: row.get("store"),
                app_id: row.get("app_id"),
                product_id: row.get("product_identifier"),
                expires_at: row
                    .get::<_, Option<DateTime<Utc>>>("expires_date")
                    .map(|date| date.timestamp_millis()),
                auto_renew: row
                    .get::<_, Option<DateTime<Utc>>>("unsubscribe_detected_at")
                    .is_none(),
                billing_issue: row
                    .get::<_, Option<DateTime<Utc>>>("billing_issues_detected_at")
                    .is_some(),
                grace_until: row
                    .get::<_, Option<DateTime<Utc>>>("grace_period_expires_date")
                    .map(|date| date.timestamp_millis()),
                family_shared: row.get::<_, String>("ownership_type") == "FAMILY_SHARED",
                offering: row.get("presented_offering_id"),
                cancel_survey_reason: row.get("cancel_survey_reason"),
                unsubscribe_at: row
                    .get::<_, Option<DateTime<Utc>>>("unsubscribe_detected_at")
                    .map(|date| date.timestamp_millis()),
            });
        }
        if load_views {
            // One minute before enrollment is inclusive of the same minute; PostgreSQL's
            // `interval '1 minute'` and SQLite's time functions have no shared spelling, so the
            // comparison and the per-customer minimum happen here, over the rows the query returns.
            let rows = client
                .query(
                    "select x.customer_id, x.occurred_at, en.enrolled_at \
                     from sdk_events x \
                     join experiment_enrollments en \
                       on en.experiment_id = $1 and en.customer_id = x.customer_id \
                     where x.customer_id = any($2) and x.project_id = $3 and x.is_sandbox = $4 \
                       and x.type in ('paywall_impression', 'custom_paywall_impression')",
                    &[&experiment.id, &part, &experiment.project_id, &sandbox],
                )
                .await?;
            let mut earliest: std::collections::BTreeMap<String, DateTime<Utc>> =
                std::collections::BTreeMap::new();
            for row in &rows {
                let occurred_at: DateTime<Utc> = row.get("occurred_at");
                let enrolled_at: DateTime<Utc> = row.get("enrolled_at");
                if occurred_at.timestamp_millis() < enrolled_at.timestamp_millis() - 60_000 {
                    continue;
                }
                earliest
                    .entry(row.get("customer_id"))
                    .and_modify(|first| {
                        if occurred_at < *first {
                            *first = occurred_at;
                        }
                    })
                    .or_insert(occurred_at);
            }
            for (customer_id, at) in earliest {
                paywall_views.push(ResultsPaywallView {
                    customer_id,
                    at: at.timestamp_millis(),
                });
            }
        }
        let rows = client
            .query(
                "select customer_id, event_timestamp_ms as at, \
                   payload->'event'->>'store' as store, \
                   payload->'event'->>'product_id' as product_id \
                 from events where customer_id = any($1) and environment = $2 \
                   and type = 'BILLING_ISSUE'",
                &[&part, &environment],
            )
            .await?;
        for row in &rows {
            lifecycle.push(ResultsLifecycle {
                customer_id: row.get("customer_id"),
                store: row
                    .get::<_, Option<String>>("store")
                    .unwrap_or_default()
                    .to_lowercase(),
                product_id: row
                    .get::<_, Option<String>>("product_id")
                    .unwrap_or_default(),
                at: row.get("at"),
            });
        }
    }

    // Events stored before the app user id was known have no `customer_id`: they are found through
    // the aliases once, from a minute before the experiment started.
    if load_views {
        let since = DateTime::from_timestamp_millis(
            experiment
                .started_at
                .map(|started| started.timestamp_millis())
                .unwrap_or(0)
                - 60_000,
        )
        .unwrap_or_else(Utc::now);
        let rows = client
            .query(
                "select a.customer_id, x.occurred_at from sdk_events x \
                 join customer_aliases a \
                   on a.project_id = x.project_id and a.app_user_id = x.app_user_id \
                 join experiment_enrollments en \
                   on en.experiment_id = $1 and en.customer_id = a.customer_id \
                 where x.project_id = $2 and x.is_sandbox = $3 \
                   and x.type in ('paywall_impression', 'custom_paywall_impression') \
                   and x.customer_id is null and x.occurred_at >= $4",
                &[&experiment.id, &experiment.project_id, &sandbox, &since],
            )
            .await?;
        for row in &rows {
            paywall_views.push(ResultsPaywallView {
                customer_id: row.get("customer_id"),
                at: row
                    .get::<_, DateTime<Utc>>("occurred_at")
                    .timestamp_millis(),
            });
        }
    }

    let products = client
        .query(
            "select app_id, store_identifier, type, duration from products where project_id = $1",
            &[&experiment.project_id],
        )
        .await?;
    let products: Vec<ResultsProduct> = products
        .iter()
        .map(|row| ResultsProduct {
            app_id: row.get("app_id"),
            store_identifier: row.get("store_identifier"),
            kind: row.get("type"),
            duration: row.get("duration"),
        })
        .collect();

    Ok(ResultsData {
        enrollments,
        enrolled_by_variant,
        enrolled_total,
        sampled,
        customers,
        txs,
        products,
        sub_states,
        lifecycle,
        paywall_views,
    })
}

/// `enrollmentsOf`: the customer's enrollments in an event's `experiments` shape.
pub async fn enrollments_of(client: &Client, customer_id: &str) -> Result<Vec<Value>, QueryError> {
    let rows = client
        .query(
            "select experiment_id, variant, enrolled_at from experiment_enrollments \
             where customer_id = $1 order by enrolled_at, experiment_id",
            &[&customer_id],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| {
            let enrolled_at: DateTime<Utc> = row.get("enrolled_at");
            json!({
                "experiment_id": row.get::<_, String>("experiment_id"),
                "experiment_variant": row.get::<_, String>("variant"),
                "enrolled_at_ms": enrolled_at.timestamp_millis(),
            })
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn issue(value: Value) -> (String, String) {
        let error = parse_experiment_create(&value).expect_err("invalid body");
        (error.path, error.message)
    }

    fn update_issue(value: Value) -> (String, String) {
        let error = parse_experiment_update(&value).expect_err("invalid body");
        (error.path, error.message)
    }

    fn valid_variants() -> Value {
        json!([
            { "offering_id": "ofr_a" },
            { "offering_id": "ofr_b", "name": " Annual ", "placements": { "gate": "ofr_a", "none": null } }
        ])
    }

    #[test]
    fn parses_the_experiment_bodies_like_zod() {
        let body = parse_experiment_create(&json!({
            "name": "  Annual first  ",
            "type": "price_point",
            "primary_metric": "realized_ltv_per_customer",
            "secondary_metrics": ["conversion_to_paying"],
            "notes": "## Hypothesis",
            "enrollment": "new_and_existing",
            "track_paywall_views": true,
            "audience_id": "aud_us",
            "enrollment_percent": 25,
            "variants": valid_variants(),
        }))
        .expect("valid");
        assert_eq!(body.name, "Annual first");
        assert_eq!(body.patch.kind.as_deref(), Some("price_point"));
        assert_eq!(
            body.patch.secondary_metrics.as_deref(),
            Some(vec!["conversion_to_paying".to_owned()].as_slice())
        );
        assert_eq!(body.patch.enrollment_percent, Some(25));
        let variants = body.patch.variants.expect("variants");
        assert_eq!(variants[0].id, None);
        assert_eq!(variants[1].name.as_deref(), Some("Annual"));
        assert_eq!(
            variants[1].placements,
            Some(BTreeMap::from([
                ("gate".to_owned(), json!("ofr_a")),
                ("none".to_owned(), Value::Null),
            ]))
        );

        // Inline conditions, in the evaluator's model.
        let body = parse_experiment_create(&json!({
            "name": "x",
            "audience_rules": { "groups": [{ "conditions": [{ "field": "country", "operator": "is", "value": "US" }] }] },
            "variants": valid_variants(),
        }))
        .expect("rules");
        let rules = body.patch.audience_rules.expect("some").expect("rules");
        assert_eq!(rules.groups.len(), 1);
        assert_eq!(rules.groups[0].conditions[0].field, "country");

        // The update body: everything optional, null clears a nullable member.
        let update = parse_experiment_update(
            &json!({ "audience_id": null, "audience_rules": null, "notes": "" }),
        )
        .expect("valid");
        assert_eq!(update.audience_id, Some(None));
        assert_eq!(update.audience_rules, Some(None));
        assert_eq!(update.notes.as_deref(), Some(""));
        assert_eq!(update.name, None);
        assert_eq!(
            parse_experiment_update(&json!({})).expect("empty"),
            ExperimentPatch::default()
        );
        // A variant id is accepted only by its position (checked by the route) but must be an enum.
        let body = parse_experiment_create(&json!({
            "name": "x",
            "variants": [
                { "id": "a", "offering_id": "ofr_a" },
                { "id": "b", "offering_id": "ofr_b" },
            ],
        }))
        .expect("ids");
        assert_eq!(
            body.patch.variants.expect("variants")[1].id.as_deref(),
            Some("b")
        );
    }

    #[test]
    fn rejects_what_zod_rejects_with_the_zod_message() {
        let variants = valid_variants();
        let kinds = "Expected 'introductory_offer' | 'free_trial_offer' | 'paywall_design' | \
                     'price_point' | 'subscription_duration' | 'subscription_ordering' | 'other'";
        assert_eq!(
            issue(json!([])),
            ("".to_owned(), "Expected object, received array".to_owned())
        );
        assert_eq!(issue(json!({})), ("name".to_owned(), "Required".to_owned()));
        assert_eq!(
            issue(json!({ "name": "x", "type": null })),
            ("type".to_owned(), format!("{kinds}, received null"))
        );
        assert_eq!(
            issue(json!({ "name": "   " })),
            (
                "name".to_owned(),
                "String must contain at least 1 character(s)".to_owned()
            )
        );
        assert_eq!(
            issue(json!({ "name": "x", "type": "pricing" })),
            (
                "type".to_owned(),
                format!("Invalid enum value. {kinds}, received 'pricing'")
            )
        );
        assert_eq!(
            issue(json!({ "name": "x", "enrollment_percent": 0 })),
            (
                "enrollment_percent".to_owned(),
                "Number must be greater than or equal to 1".to_owned()
            )
        );
        assert_eq!(
            issue(json!({ "name": "x", "enrollment_percent": 101 })),
            (
                "enrollment_percent".to_owned(),
                "Number must be less than or equal to 100".to_owned()
            )
        );
        assert_eq!(
            issue(json!({ "name": "x", "enrollment_percent": 1.5 })),
            (
                "enrollment_percent".to_owned(),
                "Expected integer, received float".to_owned()
            )
        );
        assert_eq!(
            issue(json!({ "name": "x", "enrollment_percent": null })),
            (
                "enrollment_percent".to_owned(),
                "Expected number, received null".to_owned()
            )
        );
        assert_eq!(
            issue(json!({ "name": "x", "track_paywall_views": "yes" })),
            (
                "track_paywall_views".to_owned(),
                "Expected boolean, received string".to_owned()
            )
        );
        assert_eq!(
            issue(json!({ "name": "x", "secondary_metrics": ["nope"] })),
            (
                "secondary_metrics.0".to_owned(),
                format!(
                    "Invalid enum value. Expected {}, received 'nope'",
                    METRICS
                        .iter()
                        .map(|metric| format!("'{metric}'"))
                        .collect::<Vec<_>>()
                        .join(" | ")
                )
            )
        );
        assert_eq!(
            issue(json!({ "name": "x", "variants": [valid_variants()[0].clone()] })),
            (
                "variants".to_owned(),
                "Array must contain at least 2 element(s)".to_owned()
            )
        );
        let five = json!([
            { "offering_id": "a" }, { "offering_id": "b" }, { "offering_id": "c" },
            { "offering_id": "d" }, { "offering_id": "e" }
        ]);
        assert_eq!(
            issue(json!({ "name": "x", "variants": five })),
            (
                "variants".to_owned(),
                "Array must contain at most 4 element(s)".to_owned()
            )
        );
        assert_eq!(
            issue(
                json!({ "name": "x", "variants": [{ "offering_id": "a" }, { "offering_id": "" }] })
            ),
            (
                "variants.1.offering_id".to_owned(),
                "String must contain at least 1 character(s)".to_owned()
            )
        );
        assert_eq!(
            issue(
                json!({ "name": "x", "variants": [{ "offering_id": "a" }, { "offering_id": "b", "placements": { "gate": "" } }] })
            ),
            (
                "variants.1.placements.gate".to_owned(),
                "String must contain at least 1 character(s)".to_owned()
            )
        );
        assert_eq!(
            issue(
                json!({ "name": "x", "variants": [{ "offering_id": "a" }, { "offering_id": "b", "extra": 1 }] })
            ),
            (
                "variants.1".to_owned(),
                "Unrecognized key(s) in object: 'extra'".to_owned()
            )
        );
        assert_eq!(
            issue(json!({ "name": "x", "variants": variants, "extra": 1 })),
            (
                "".to_owned(),
                "Unrecognized key(s) in object: 'extra'".to_owned()
            )
        );
        // The update body reports the same messages with everything optional.
        assert_eq!(
            update_issue(json!({ "name": 3 })),
            (
                "name".to_owned(),
                "Expected string, received number".to_owned()
            )
        );
        assert_eq!(
            update_issue(json!({ "extra": true })),
            (
                "".to_owned(),
                "Unrecognized key(s) in object: 'extra'".to_owned()
            )
        );
    }

    #[test]
    fn parses_the_reorder_and_estimate_bodies() {
        assert_eq!(
            parse_reorder(&json!({ "experiment_ids": ["a", "b"] })).expect("valid"),
            vec!["a".to_owned(), "b".to_owned()]
        );
        let error = parse_reorder(&json!({})).expect_err("required");
        assert_eq!(
            (error.path.as_str(), error.message.as_str()),
            ("experiment_ids", "Required")
        );
        let error = parse_reorder(&json!({ "experiment_ids": [] })).expect_err("empty");
        assert_eq!(error.message, "Array must contain at least 1 element(s)");
        let error = parse_reorder(&json!({ "experiment_ids": [""] })).expect_err("blank");
        assert_eq!(
            (error.path.as_str(), error.message.as_str()),
            (
                "experiment_ids.0",
                "String must contain at least 1 character(s)"
            )
        );
        let error =
            parse_reorder(&json!({ "experiment_ids": ["a"], "extra": 1 })).expect_err("extra");
        assert_eq!(error.message, "Unrecognized key(s) in object: 'extra'");

        let estimate = parse_estimate(&json!({
            "audience_id": "aud_us",
            "enrollment": "new_and_existing",
            "enrollment_percent": 50,
            "variant_count": 3,
        }))
        .expect("valid");
        assert_eq!(estimate.audience_id, Some(Some("aud_us".to_owned())));
        assert_eq!(estimate.enrollment_percent, Some(50));
        assert_eq!(estimate.variant_count, Some(3));
        let error = parse_estimate(&json!({ "variant_count": 1 })).expect_err("too small");
        assert_eq!(
            (error.path.as_str(), error.message.as_str()),
            ("variant_count", "Number must be greater than or equal to 2")
        );
        let error = parse_estimate(&json!({ "audience_id": 3 })).expect_err("number");
        assert_eq!(
            (error.path.as_str(), error.message.as_str()),
            ("audience_id", "Expected string, received number")
        );
    }

    #[test]
    fn buckets_and_assigns_like_the_typescript() {
        // Golden values computed with `node` against `packages/core/src/experiments/bucketing.ts`.
        assert_eq!(hash16("exp_trgt_0001:enroll:cus_trgt_exp"), 34277);
        assert_eq!(enroll_bucket("exp_trgt_0001", "cus_trgt_exp"), 77);
        assert_eq!(hash16("exp:enroll:é"), 32796);
        assert_eq!(enroll_bucket("exp", "é"), 96);
        assert_eq!(hash16("exp_1:enroll:cus_1"), 13829);
        assert_eq!(enroll_bucket("exp_1", "cus_1"), 29);
        let ids: Vec<String> = ["a", "b", "c"].iter().map(|id| (*id).to_owned()).collect();
        assert_eq!(assign_variant("exp_trgt_0001", "cus_trgt_exp", &ids), "c");
        assert_eq!(assign_variant("exp_1", "cus_1", &ids), "a");
        assert_eq!(assign_variant("prexp12345", "user-42", &ids), "c");
        // The index table for 2, 3 and 4 variants, from the same run.
        let table = [
            (0u16, [0usize, 0, 0]),
            (1, [0, 1, 0]),
            (49, [0, 1, 1]),
            (50, [1, 2, 2]),
            (98, [1, 2, 3]),
            (99, [1, 0, 3]),
            (100, [0, 1, 0]),
            (65535, [0, 0, 1]),
        ];
        for (hash, expected) in table {
            assert_eq!(variant_index(hash, 2), expected[0], "{hash}");
            assert_eq!(variant_index(hash, 3), expected[1], "{hash}");
            assert_eq!(variant_index(hash, 4), expected[2], "{hash}");
        }
        assert_eq!(variant_index(10, 1), 0);
        assert_eq!(variant_index(10, 0), 0);
    }

    #[test]
    fn variants_fall_back_to_the_old_pair() {
        fn row(variants: Value, a: Option<&str>, b: Option<&str>) -> ExperimentRow {
            ExperimentRow {
                id: "exp".to_owned(),
                project_id: "proj".to_owned(),
                name: "x".to_owned(),
                status: "draft".to_owned(),
                kind: "other".to_owned(),
                primary_metric: "initial_conversion_rate".to_owned(),
                secondary_metrics: json!([]),
                notes: String::new(),
                enrollment: "new".to_owned(),
                track_paywall_views: false,
                audience_id: None,
                audience_rules: None,
                enrollment_percent: 100,
                variants,
                priority: 1,
                offering_a: a.map(str::to_owned),
                offering_b: b.map(str::to_owned),
                started_at: None,
                paused_at: None,
                stopped_at: None,
                created_at: chrono::DateTime::from_timestamp_millis(0).unwrap(),
                updated_at: None,
            }
        }
        let old = row(json!([]), Some("ofr_a"), None);
        assert_eq!(
            variants_json(&old),
            json!([
                { "id": "a", "name": "Control", "offering_id": "ofr_a", "placements": {} },
                { "id": "b", "name": "Treatment B", "offering_id": "", "placements": {} },
            ])
        );
        let stored =
            json!([{ "id": "a", "name": "Control", "offering_id": "ofr_a", "placements": {} }]);
        assert_eq!(variants_json(&row(stored.clone(), None, None)), stored);
        let variants = variants_of(&old);
        assert_eq!(variants[0].offering_id, "ofr_a");
        assert_eq!(variants[1].name, "Treatment B");

        assert!(placement_id("onboarding_end"));
        assert!(placement_id("a.b-c_1"));
        assert!(!placement_id(""));
        assert!(!placement_id("a b"));
        assert!(!placement_id(&"a".repeat(101)));
        assert_eq!(
            variant_signature(
                "ofr_a",
                &BTreeMap::from([("gate".to_owned(), json!("ofr_b"))])
            ),
            variant_signature(
                "ofr_a",
                &BTreeMap::from([("gate".to_owned(), json!("ofr_b"))])
            )
        );
    }
}
