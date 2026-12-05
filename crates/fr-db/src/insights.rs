//! `ai_insights`: the weekly AI growth insights the dashboard reads and writes.
//!
//! Ported from the storage half of `apps/server/src/services/insights/generate.ts`: one row per
//! project and ISO week (Monday, UTC), the claim that lets at most one generation of a week run,
//! the `ready` row with the digest and the pack it rests on, and the `error` row that keeps the
//! week's failure visible to the dashboard. The model call and the pack itself live in the API
//! (`crates/fr-api/src/v2/insights.rs`); this module is only the SQL.

use chrono::{DateTime, Utc};
use serde_json::Value;

use crate::client::Client;
use crate::db::{Executor, Row};
use crate::models::QueryError;

/// A "running" row older than this is taken over (the generating isolate died), like the
/// TypeScript's `STALE_RUN_MS`.
pub const STALE_RUN_MS: i64 = 10 * 60_000;

/// One `ai_insights` row, as the dashboard reads it.
#[derive(Debug, Clone, PartialEq)]
pub struct InsightRow {
    pub week: String,
    /// `running`, `ready` or `error`.
    pub status: String,
    pub insights: Value,
    pub provider: Option<String>,
    pub model: Option<String>,
    pub error: Option<String>,
    pub generated_at: Option<DateTime<Utc>>,
}

fn insight_row(row: &Row) -> InsightRow {
    InsightRow {
        week: row.get("week"),
        status: row.get("status"),
        insights: row.get("insights"),
        provider: row.get("provider"),
        model: row.get("model"),
        error: row.get("error"),
        generated_at: row.get("generated_at"),
    }
}

/// `displayInsights`: the newest three weeks, newest first. A ready row of an earlier week stays
/// visible while this week's is written or failed.
pub async fn recent_rows(client: &Client, project_id: &str) -> Result<Vec<InsightRow>, QueryError> {
    let rows = client
        .query(
            "select week, status, insights, provider, model, error, generated_at from ai_insights \
             where project_id = $1 order by week desc limit 3",
            &[&project_id],
        )
        .await?;
    Ok(rows.iter().map(insight_row).collect())
}

/// The project fields the insights need: its name (the prompt and pack), its AI setting
/// (`disabled` refuses generation) and whether it shares benchmarks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InsightProject {
    pub name: String,
    pub ai_access: String,
    pub benchmarks_share: bool,
}

pub async fn project(
    client: &Client,
    project_id: &str,
) -> Result<Option<InsightProject>, QueryError> {
    let row = client
        .query_opt(
            "select name, ai_access, benchmarks_share from projects where id = $1 limit 1",
            &[&project_id],
        )
        .await?;
    Ok(row.map(|row| InsightProject {
        name: row.get("name"),
        ai_access: row.get("ai_access"),
        benchmarks_share: row.get("benchmarks_share"),
    }))
}

/// Claims this week's row for generation. `false` when another generation of it is running (its
/// `updated_at` is inside [`STALE_RUN_MS`]), which the route answers with 409.
pub async fn claim(
    client: &Client,
    project_id: &str,
    week: &str,
    now: DateTime<Utc>,
) -> Result<bool, QueryError> {
    let stale_before = now - chrono::Duration::milliseconds(STALE_RUN_MS);
    let rows = client
        .query(
            "insert into ai_insights (project_id, week, status, insights, updated_at) \
             values ($1, $2, 'running', '[]', $3) \
             on conflict (project_id, week) do update \
               set status = 'running', error = null, updated_at = $3 \
               where ai_insights.status <> 'running' or ai_insights.updated_at < $4 \
             returning week",
            &[&project_id, &week, &now, &stale_before],
        )
        .await?;
    Ok(!rows.is_empty())
}

/// Stores the week's digest: `ready`, with the model that wrote it and the pack it cites.
#[allow(clippy::too_many_arguments)]
pub async fn save_ready(
    client: &Client,
    project_id: &str,
    week: &str,
    insights: &Value,
    data: &Value,
    provider: &str,
    model: &str,
    generated_by: &str,
    now: DateTime<Utc>,
) -> Result<(), QueryError> {
    client
        .execute(
            "update ai_insights set status = 'ready', insights = $3, data = $4, provider = $5, \
             model = $6, error = null, generated_by = $7, generated_at = $8, updated_at = $8 \
             where project_id = $1 and week = $2",
            &[
                &project_id,
                &week,
                insights,
                data,
                &provider,
                &model,
                &generated_by,
                &now,
            ],
        )
        .await?;
    Ok(())
}

/// Marks the week's row `error`; the digest (if an earlier generation stored one) is left alone.
pub async fn save_error(
    client: &Client,
    project_id: &str,
    week: &str,
    message: &str,
    now: DateTime<Utc>,
) -> Result<(), QueryError> {
    let message: String = message.chars().take(500).collect();
    client
        .execute(
            "update ai_insights set status = 'error', error = $3, updated_at = $4 \
             where project_id = $1 and week = $2",
            &[&project_id, &week, &message, &now],
        )
        .await?;
    Ok(())
}

/// The digest of one week as the email needs it (`emailDigest`'s first select).
#[derive(Debug, Clone, PartialEq)]
pub struct DigestRow {
    /// `running`, `ready` or `error`.
    pub status: String,
    pub insights: Value,
    pub emailed_at: Option<DateTime<Utc>>,
}

pub async fn ready_digest(
    client: &Client,
    project_id: &str,
    week: &str,
) -> Result<Option<DigestRow>, QueryError> {
    let row = client
        .query_opt(
            "select status, insights, emailed_at from ai_insights \
             where project_id = $1 and week = $2 limit 1",
            &[&project_id, &week],
        )
        .await?;
    Ok(row.map(|row| DigestRow {
        status: row.get("status"),
        insights: row.get("insights"),
        emailed_at: row.get("emailed_at"),
    }))
}

/// Claims the week's digest for emailing (`emailed_at` is null until this wins). True once per row.
pub async fn claim_email(
    client: &Client,
    project_id: &str,
    week: &str,
    now: DateTime<Utc>,
) -> Result<bool, QueryError> {
    let updated = client
        .execute(
            "update ai_insights set emailed_at = $3 \
             where project_id = $1 and week = $2 and emailed_at is null",
            &[&project_id, &week, &now],
        )
        .await?;
    Ok(updated > 0)
}

/// A project whose ready digest for `week` was never emailed and whose AI is still on
/// (`runInsightsDigest`'s first step, one project per call).
pub async fn pending_digest_project(
    client: &Client,
    week: &str,
) -> Result<Option<String>, QueryError> {
    let row = client
        .query_opt(
            "select i.project_id from ai_insights i join projects p on p.id = i.project_id \
             where i.week = $1 and i.status = 'ready' and i.emailed_at is null \
             and p.ai_access <> 'disabled' limit 1",
            &[&week],
        )
        .await?;
    Ok(row.map(|row| row.get("project_id")))
}

/// A project due a digest this week: AI on, production revenue since `since`, no row for the week
/// yet (`runInsightsDigest`'s second step, lowest id first).
pub async fn due_digest_project(
    client: &Client,
    week: &str,
    since: DateTime<Utc>,
) -> Result<Option<String>, QueryError> {
    let row = client
        .query_opt(
            "select p.id from projects p \
             where p.ai_access <> 'disabled' \
             and exists (select 1 from transactions t where t.project_id = p.id \
               and t.is_sandbox = false and t.revenue_usd > 0 and t.purchased_at > $2) \
             and not exists (select 1 from ai_insights i where i.project_id = p.id and i.week = $1) \
             order by p.id limit 1",
            &[&week, &since],
        )
        .await?;
    Ok(row.map(|row| row.get("id")))
}

/// Records a failed scheduled generation so the next tick moves on to another project
/// (`runInsightsDigest`'s last step). An existing row (a running or written one) is left alone.
pub async fn record_scheduled_error(
    client: &Client,
    project_id: &str,
    week: &str,
    message: &str,
    now: DateTime<Utc>,
) -> Result<(), QueryError> {
    let message: String = message.chars().take(500).collect();
    client
        .execute(
            "insert into ai_insights (project_id, week, status, insights, error, generated_by, \
             updated_at) values ($1, $2, 'error', '[]', $3, 'schedule', $4) \
             on conflict (project_id, week) do nothing",
            &[&project_id, &week, &message, &now],
        )
        .await?;
    Ok(())
}

/// The person the scheduled generation reads as: the project owner when they are an admin, else
/// its oldest admin (`actorUser` with `by: "schedule"`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DigestActor {
    pub user_id: String,
    pub role: String,
}

pub async fn digest_actor(
    client: &Client,
    project_id: &str,
) -> Result<Option<DigestActor>, QueryError> {
    let row = client
        .query_opt(
            "select u.id, m.role from memberships m \
             join users u on u.id = m.user_id join projects p on p.id = m.project_id \
             where m.project_id = $1 and m.role = 'admin' \
             order by case when u.id = p.owner_user_id then 0 else 1 end, u.created_at limit 1",
            &[&project_id],
        )
        .await?;
    Ok(row.map(|row| DigestActor {
        user_id: row.get("id"),
        role: row.get("role"),
    }))
}

/// The admins the weekly digest goes to: membership `admin` and the digest switch on
/// (`emailDigest`'s admins query).
pub async fn digest_admins(
    client: &Client,
    project_id: &str,
) -> Result<Vec<(String, String)>, QueryError> {
    let rows = client
        .query(
            "select u.id, u.email from memberships m \
             join users u on u.id = m.user_id \
             where m.project_id = $1 and m.role = 'admin' and u.insights_emails = true",
            &[&project_id],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| (row.get("id"), row.get("email")))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stale_runs_use_the_typescripts_ten_minute_window() {
        let now = DateTime::parse_from_rfc3339("2026-09-01T12:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        assert_eq!(
            now - chrono::Duration::milliseconds(STALE_RUN_MS),
            DateTime::parse_from_rfc3339("2026-09-01T11:50:00Z")
                .unwrap()
                .with_timezone(&Utc)
        );
    }
}
