//! The hourly retention jobs of the tick (minute 7):
//!
//! - `pruneRejected` (`stores/rejected.ts`): rejected store notification requests older than 7 days;
//! - `pruneRateLimits` (`services/rate-limit.ts`): rate-limit windows older than 2 days;
//! - `pruneStreams` (`services/assistant/store.ts`): finished AI answer streams older than a day;
//! - `purgeFunnelClientContext` (`services/web/funnels.ts`): funnel visitors' IP address and user
//!   agent (kept for Meta and Branch) are removed 7 days after the event, in `funnel_events` and in
//!   the stored FUNNEL_* events — the 7-day privacy promise.

use chrono::{DateTime, Duration, Utc};
use fr_db::Executor;

/// `REJECTED_KEEP_MS`.
const REJECTED_KEEP_DAYS: i64 = 7;
/// `FUNNEL_CLIENT_RETENTION_MS`: Meta takes website events up to 7 days old.
pub(crate) const FUNNEL_CLIENT_RETENTION_DAYS: i64 = 7;
/// `FUNNEL_CLIENT_KINDS`: the integrations that use the visitor's IP address and user agent.
const FUNNEL_CLIENT_KINDS: [&str; 2] = ["meta", "branch"];
/// The event types of funnel webhooks (`FUNNEL_TYPES`).
const FUNNEL_TYPES: [&str; 3] = ["FUNNEL_VIEWED", "FUNNEL_STEP_COMPLETED", "FUNNEL_PURCHASE"];

/// The three deletions; returns how many rows went.
pub(crate) async fn prune(
    client: &fr_db::Client,
    now: DateTime<Utc>,
) -> Result<u64, fr_db::models::QueryError> {
    let rejected = client
        .execute(
            "delete from store_notifications where rejected = true and created_at < $1",
            &[&(now - Duration::days(REJECTED_KEEP_DAYS))],
        )
        .await?;
    let windows = client
        .execute(
            "delete from rate_limits where window_start < $1",
            &[&(now - Duration::days(2))],
        )
        .await?;
    let streams = client
        .execute(
            "delete from ai_streams where status <> 'streaming' and updated_at < $1",
            &[&(now - Duration::days(1))],
        )
        .await?;
    Ok(rejected + windows + streams)
}

/// `purgeFunnelClientContext`: over the week before the cutoff (older rows were purged by earlier
/// runs), funnel by funnel and project by project so the indexes bound it. Returns the rows changed.
pub(crate) async fn purge_funnel_client_context(
    client: &fr_db::Client,
    now: DateTime<Utc>,
) -> Result<u64, fr_db::models::QueryError> {
    let cutoff = now - Duration::days(FUNNEL_CLIENT_RETENTION_DAYS);
    let from = cutoff - Duration::days(FUNNEL_CLIENT_RETENTION_DAYS);
    let funnels: Vec<(String, String)> = client
        .query("select id, project_id from funnels", &[])
        .await?
        .iter()
        .map(|row| (row.get("id"), row.get("project_id")))
        .collect();
    let mut changed = 0;
    for (funnel_id, _) in &funnels {
        changed += client
            .execute(
                "update funnel_events set properties = \
                   json_remove(properties, '$.client_ip', '$.client_user_agent') \
                 where funnel_id = $1 and created_at >= $2 and created_at < $3 \
                   and (json_type(properties, '$.client_ip') is not null \
                     or json_type(properties, '$.client_user_agent') is not null)",
                &[funnel_id, &from, &cutoff],
            )
            .await?;
    }
    // Projects with a funnel, or with Meta or Branch (a project may have deleted its funnels since).
    let kinds: Vec<String> = FUNNEL_CLIENT_KINDS
        .iter()
        .map(|k| (*k).to_owned())
        .collect();
    let mut projects: Vec<String> = client
        .query(
            "select distinct project_id from integrations where kind = any($1)",
            &[&kinds],
        )
        .await?
        .iter()
        .map(|row| row.get("project_id"))
        .collect();
    projects.extend(funnels.into_iter().map(|(_, project)| project));
    projects.sort();
    projects.dedup();
    let types: Vec<String> = FUNNEL_TYPES.iter().map(|t| (*t).to_owned()).collect();
    for project_id in &projects {
        changed += client
            .execute(
                "update events set payload = \
                   json_remove(payload, '$.event.client_ip', '$.event.client_user_agent') \
                 where project_id = $1 and created_at >= $2 and created_at < $3 \
                   and type = any($4) \
                   and (json_type(payload, '$.event.client_ip') is not null \
                     or json_type(payload, '$.event.client_user_agent') is not null)",
                &[project_id, &from, &cutoff, &types],
            )
            .await?;
    }
    Ok(changed)
}
