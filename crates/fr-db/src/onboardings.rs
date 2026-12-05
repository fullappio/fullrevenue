//! Database queries for Adapty-style onboardings, versions, and funnel events.

use chrono::{DateTime, Utc};
use serde_json::Value;

use crate::client::Client;
use crate::db::{Executor, Row};
use crate::models::QueryError;

#[derive(Debug, Clone, PartialEq)]
pub struct OnboardingRow {
    pub id: String,
    pub project_id: String,
    pub identifier: String,
    pub name: String,
    pub placement: Option<String>,
    pub status: String,
    pub revision: i32,
    pub audience_id: Option<String>,
    pub priority: i32,
    pub draft: Option<Value>,
    pub published: Option<Value>,
    pub published_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct OnboardingVersionRow {
    pub id: String,
    pub onboarding_id: String,
    pub project_id: String,
    pub revision: i32,
    pub state: String,
    pub doc_json: Value,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct OnboardingEventRow {
    pub id: String,
    pub project_id: String,
    pub app_id: Option<String>,
    pub onboarding_id: String,
    pub revision: Option<i32>,
    pub customer_id: Option<String>,
    pub app_user_id: String,
    pub session_id: String,
    pub event_type: String,
    pub screen_id: Option<String>,
    pub payload: Value,
    pub environment: String,
    pub occurred_at: DateTime<Utc>,
}

const COLS: &str = "id, project_id, identifier, name, placement, status, revision, audience_id, \
                    priority, draft, published, published_at, created_at, updated_at";

fn from_row(row: &Row) -> OnboardingRow {
    OnboardingRow {
        id: row.get("id"),
        project_id: row.get("project_id"),
        identifier: row.get("identifier"),
        name: row.get("name"),
        placement: row.get("placement"),
        status: row.get("status"),
        revision: row.get("revision"),
        audience_id: row.get("audience_id"),
        priority: row.get("priority"),
        draft: row.get("draft"),
        published: row.get("published"),
        published_at: row.get("published_at"),
        created_at: row.get("created_at"),
        updated_at: row.get("updated_at"),
    }
}

pub async fn list(client: &Client, project_id: &str) -> Result<Vec<OnboardingRow>, QueryError> {
    let sql = format!(
        "select {COLS} from onboardings where project_id = $1 order by priority asc, created_at desc, id"
    );
    let rows = client.query(&sql, &[&project_id]).await?;
    Ok(rows.iter().map(from_row).collect())
}

pub async fn list_published(
    client: &Client,
    project_id: &str,
    placement: Option<&str>,
) -> Result<Vec<OnboardingRow>, QueryError> {
    if let Some(p) = placement.filter(|s| !s.is_empty()) {
        let sql = format!(
            "select {COLS} from onboardings \
             where project_id = $1 and status = 'published' and published is not null \
             and (placement = $2 or placement is null) \
             order by case when placement = $2 then 0 else 1 end, priority asc, updated_at desc"
        );
        let rows = client.query(&sql, &[&project_id, &p]).await?;
        Ok(rows.iter().map(from_row).collect())
    } else {
        let sql = format!(
            "select {COLS} from onboardings \
             where project_id = $1 and status = 'published' and published is not null \
             order by priority asc, updated_at desc"
        );
        let rows = client.query(&sql, &[&project_id]).await?;
        Ok(rows.iter().map(from_row).collect())
    }
}

pub async fn find(
    client: &Client,
    project_id: &str,
    id: &str,
) -> Result<Option<OnboardingRow>, QueryError> {
    let sql = format!("select {COLS} from onboardings where project_id = $1 and id = $2 limit 1");
    let row = client.query_opt(&sql, &[&project_id, &id]).await?;
    Ok(row.as_ref().map(from_row))
}

pub async fn find_by_identifier(
    client: &Client,
    project_id: &str,
    identifier: &str,
) -> Result<Option<OnboardingRow>, QueryError> {
    let sql =
        format!("select {COLS} from onboardings where project_id = $1 and identifier = $2 limit 1");
    let row = client.query_opt(&sql, &[&project_id, &identifier]).await?;
    Ok(row.as_ref().map(from_row))
}

pub struct NewOnboarding<'a> {
    pub id: &'a str,
    pub project_id: &'a str,
    pub identifier: &'a str,
    pub name: &'a str,
    pub placement: Option<&'a str>,
    pub audience_id: Option<&'a str>,
    pub priority: i32,
    pub draft: Option<&'a Value>,
    pub now: DateTime<Utc>,
}

pub async fn insert(
    client: &Client,
    item: &NewOnboarding<'_>,
) -> Result<OnboardingRow, QueryError> {
    let sql = format!(
        "insert into onboardings (id, project_id, identifier, name, placement, status, revision, \
           audience_id, priority, draft, published, published_at, created_at, updated_at) \
         values ($1, $2, $3, $4, $5, 'draft', 1, $6, $7, $8, null, null, $9, $9) returning {COLS}"
    );
    let row = client
        .query_one(
            &sql,
            &[
                &item.id,
                &item.project_id,
                &item.identifier,
                &item.name,
                &item.placement,
                &item.audience_id,
                &item.priority,
                &item.draft,
                &item.now,
            ],
        )
        .await?;
    Ok(from_row(&row))
}

pub async fn save(client: &Client, row: &OnboardingRow) -> Result<OnboardingRow, QueryError> {
    let sql = format!(
        "update onboardings set identifier = $3, name = $4, placement = $5, status = $6, \
           revision = $7, audience_id = $8, priority = $9, draft = $10, published = $11, \
           published_at = $12, updated_at = $13 \
         where project_id = $1 and id = $2 returning {COLS}"
    );
    let updated = client
        .query_one(
            &sql,
            &[
                &row.project_id,
                &row.id,
                &row.identifier,
                &row.name,
                &row.placement,
                &row.status,
                &row.revision,
                &row.audience_id,
                &row.priority,
                &row.draft,
                &row.published,
                &row.published_at,
                &row.updated_at,
            ],
        )
        .await?;
    Ok(from_row(&updated))
}

pub async fn delete(client: &Client, project_id: &str, id: &str) -> Result<bool, QueryError> {
    let n = client
        .execute(
            "delete from onboardings where project_id = $1 and id = $2",
            &[&project_id, &id],
        )
        .await?;
    Ok(n > 0)
}

#[allow(clippy::too_many_arguments)]
pub async fn insert_version(
    client: &Client,
    id: &str,
    onboarding_id: &str,
    project_id: &str,
    revision: i32,
    state: &str,
    doc_json: &Value,
    now: DateTime<Utc>,
) -> Result<(), QueryError> {
    client
        .execute(
            "insert into onboarding_versions (id, onboarding_id, project_id, revision, state, doc_json, created_at) \
             values ($1, $2, $3, $4, $5, $6, $7)",
            &[
                &id,
                &onboarding_id,
                &project_id,
                &revision,
                &state,
                &doc_json,
                &now,
            ],
        )
        .await?;
    Ok(())
}

pub async fn list_versions(
    client: &Client,
    project_id: &str,
    onboarding_id: &str,
) -> Result<Vec<OnboardingVersionRow>, QueryError> {
    let rows = client
        .query(
            "select id, onboarding_id, project_id, revision, state, doc_json, created_at \
             from onboarding_versions where project_id = $1 and onboarding_id = $2 \
             order by revision desc, created_at desc limit 50",
            &[&project_id, &onboarding_id],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|r| OnboardingVersionRow {
            id: r.get("id"),
            onboarding_id: r.get("onboarding_id"),
            project_id: r.get("project_id"),
            revision: r.get("revision"),
            state: r.get("state"),
            doc_json: r.get("doc_json"),
            created_at: r.get("created_at"),
        })
        .collect())
}

pub struct NewOnboardingEvent<'a> {
    pub id: &'a str,
    pub project_id: &'a str,
    pub app_id: Option<&'a str>,
    pub onboarding_id: &'a str,
    pub revision: Option<i32>,
    pub customer_id: Option<&'a str>,
    pub app_user_id: &'a str,
    pub session_id: &'a str,
    pub event_type: &'a str,
    pub screen_id: Option<&'a str>,
    pub payload: &'a Value,
    pub environment: &'a str,
    pub occurred_at: DateTime<Utc>,
    pub created_at: DateTime<Utc>,
}

/// Inserts an onboarding event idempotently (duplicate event id is ignored).
pub async fn insert_event(
    client: &Client,
    ev: &NewOnboardingEvent<'_>,
) -> Result<bool, QueryError> {
    let n = client
        .execute(
            "insert into onboarding_events (id, project_id, app_id, onboarding_id, revision, \
               customer_id, app_user_id, session_id, event_type, screen_id, payload, environment, \
               occurred_at, created_at) \
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14) \
             on conflict (id) do nothing",
            &[
                &ev.id,
                &ev.project_id,
                &ev.app_id,
                &ev.onboarding_id,
                &ev.revision,
                &ev.customer_id,
                &ev.app_user_id,
                &ev.session_id,
                &ev.event_type,
                &ev.screen_id,
                &ev.payload,
                &ev.environment,
                &ev.occurred_at,
                &ev.created_at,
            ],
        )
        .await?;
    Ok(n > 0)
}

pub async fn list_events(
    client: &Client,
    project_id: &str,
    onboarding_id: &str,
    since: Option<DateTime<Utc>>,
    environment: Option<&str>,
) -> Result<Vec<OnboardingEventRow>, QueryError> {
    let mut sql = String::from(
        "select id, project_id, app_id, onboarding_id, revision, customer_id, app_user_id, \
           session_id, event_type, screen_id, payload, environment, occurred_at \
         from onboarding_events where project_id = $1 and onboarding_id = $2",
    );
    let rows = match (since, environment) {
        (Some(s), Some(env)) => {
            sql.push_str(" and occurred_at >= $3 and environment = $4 order by occurred_at asc");
            client
                .query(&sql, &[&project_id, &onboarding_id, &s, &env])
                .await?
        }
        (Some(s), None) => {
            sql.push_str(" and occurred_at >= $3 order by occurred_at asc");
            client
                .query(&sql, &[&project_id, &onboarding_id, &s])
                .await?
        }
        (None, Some(env)) => {
            sql.push_str(" and environment = $3 order by occurred_at asc");
            client
                .query(&sql, &[&project_id, &onboarding_id, &env])
                .await?
        }
        (None, None) => {
            sql.push_str(" order by occurred_at asc");
            client.query(&sql, &[&project_id, &onboarding_id]).await?
        }
    };
    Ok(rows
        .iter()
        .map(|r| OnboardingEventRow {
            id: r.get("id"),
            project_id: r.get("project_id"),
            app_id: r.get("app_id"),
            onboarding_id: r.get("onboarding_id"),
            revision: r.get("revision"),
            customer_id: r.get("customer_id"),
            app_user_id: r.get("app_user_id"),
            session_id: r.get("session_id"),
            event_type: r.get("event_type"),
            screen_id: r.get("screen_id"),
            payload: r.get("payload"),
            environment: r.get("environment"),
            occurred_at: r.get("occurred_at"),
        })
        .collect())
}
