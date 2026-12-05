//! Rows behind the chart page's extensions: saved charts, annotations and the customers behind a
//! chart. Sources, ported literally: `apps/server/src/routes/v2/saved-charts.ts`,
//! `apps/server/src/routes/v2/chart-extras.ts` and `apps/server/src/services/charts/annotations.ts`.

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use serde_json::Value;

use crate::client::Client;
use crate::models::QueryError;

use crate::db::Executor;
use crate::db::Row;
// ---- Saved charts ---------------------------------------------------------------------------

/// One `saved_charts` row.
#[derive(Debug, Clone, PartialEq)]
pub struct SavedChartRow {
    pub id: String,
    pub project_id: String,
    pub name: String,
    pub chart_name: String,
    pub view: Value,
    pub created_by: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

fn saved_chart_row(row: &Row) -> SavedChartRow {
    SavedChartRow {
        id: row.get("id"),
        project_id: row.get("project_id"),
        name: row.get("name"),
        chart_name: row.get("chart_name"),
        view: row.get("view"),
        created_by: row.get("created_by"),
        created_at: row.get("created_at"),
        updated_at: row.get("updated_at"),
    }
}

const SAVED_COLUMNS: &str =
    "id, project_id, name, chart_name, view, created_by, created_at, updated_at";

pub async fn saved_charts(
    client: &Client,
    project_id: &str,
) -> Result<Vec<SavedChartRow>, QueryError> {
    let rows = client
        .query(
            &format!("select {SAVED_COLUMNS} from saved_charts where project_id = $1"),
            &[&project_id],
        )
        .await?;
    Ok(rows.iter().map(saved_chart_row).collect())
}

pub async fn saved_chart(
    client: &Client,
    project_id: &str,
    id: &str,
) -> Result<Option<SavedChartRow>, QueryError> {
    let rows = client
        .query(
            &format!("select {SAVED_COLUMNS} from saved_charts where project_id = $1 and id = $2"),
            &[&project_id, &id],
        )
        .await?;
    Ok(rows.first().map(saved_chart_row))
}

pub struct NewSavedChart<'a> {
    pub id: &'a str,
    pub project_id: &'a str,
    pub name: &'a str,
    pub chart_name: &'a str,
    pub view: &'a Value,
    pub created_by: Option<&'a str>,
    pub now: DateTime<Utc>,
}

pub async fn insert_saved_chart(
    client: &Client,
    chart: &NewSavedChart<'_>,
) -> Result<SavedChartRow, QueryError> {
    let rows = client
        .query(
            &format!(
                "insert into saved_charts (id, project_id, name, chart_name, view, created_by, \
                 created_at, updated_at) values ($1, $2, $3, $4, $5, $6, $7, $7) returning \
                 {SAVED_COLUMNS}"
            ),
            &[
                &chart.id,
                &chart.project_id,
                &chart.name,
                &chart.chart_name,
                &chart.view,
                &chart.created_by,
                &chart.now,
            ],
        )
        .await?;
    Ok(saved_chart_row(&rows[0]))
}

pub async fn count_saved_charts(client: &Client, project_id: &str) -> Result<i64, QueryError> {
    let rows = client
        .query(
            "select count(*)::bigint as n from saved_charts where project_id = $1",
            &[&project_id],
        )
        .await?;
    Ok(rows.first().map(|row| row.get::<_, i64>("n")).unwrap_or(0))
}

pub async fn update_saved_chart(
    client: &Client,
    id: &str,
    name: Option<&str>,
    view: Option<&Value>,
    now: DateTime<Utc>,
) -> Result<SavedChartRow, QueryError> {
    let rows = client
        .query(
            &format!(
                "update saved_charts set name = coalesce($2, name), view = coalesce($3, view), \
                 updated_at = $4 where id = $1 returning {SAVED_COLUMNS}"
            ),
            &[&id, &name, &view, &now],
        )
        .await?;
    Ok(saved_chart_row(&rows[0]))
}

pub async fn delete_saved_chart(client: &Client, id: &str) -> Result<bool, QueryError> {
    let deleted = client
        .execute("delete from saved_charts where id = $1", &[&id])
        .await?;
    Ok(deleted > 0)
}

// ---- Annotations ----------------------------------------------------------------------------

/// One `chart_annotations` row.
#[derive(Debug, Clone, PartialEq)]
pub struct AnnotationRow {
    pub id: String,
    pub project_id: String,
    pub start_date: String,
    pub end_date: String,
    pub title: String,
    pub description: Option<String>,
    pub created_by: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

fn annotation_row(row: &Row) -> AnnotationRow {
    AnnotationRow {
        id: row.get("id"),
        project_id: row.get("project_id"),
        start_date: row.get("start_date"),
        end_date: row.get("end_date"),
        title: row.get("title"),
        description: row.get("description"),
        created_by: row.get("created_by"),
        created_at: row.get("created_at"),
        updated_at: row.get("updated_at"),
    }
}

const ANNOTATION_COLUMNS: &str = "id, project_id, start_date, end_date, title, description, \
    created_by, created_at, updated_at";

/// Annotations overlapping `[from, to]` (inclusive days), oldest first.
pub async fn annotations_between(
    client: &Client,
    project_id: &str,
    from: Option<&str>,
    to: Option<&str>,
) -> Result<Vec<AnnotationRow>, QueryError> {
    let rows = client
        .query(
            &format!(
                "select {ANNOTATION_COLUMNS} from chart_annotations where project_id = $1 \
                 and ($2::text is null or start_date <= $2) \
                 and ($3::text is null or end_date >= $3) \
                 order by start_date asc, id asc limit 1000"
            ),
            &[&project_id, &to, &from],
        )
        .await?;
    Ok(rows.iter().map(annotation_row).collect())
}

pub async fn annotation(
    client: &Client,
    project_id: &str,
    id: &str,
) -> Result<Option<AnnotationRow>, QueryError> {
    let rows = client
        .query(
            &format!(
                "select {ANNOTATION_COLUMNS} from chart_annotations \
                 where project_id = $1 and id = $2"
            ),
            &[&project_id, &id],
        )
        .await?;
    Ok(rows.first().map(annotation_row))
}

pub struct NewAnnotation<'a> {
    pub id: &'a str,
    pub project_id: &'a str,
    pub start_date: &'a str,
    pub end_date: &'a str,
    pub title: &'a str,
    pub description: Option<&'a str>,
    pub created_by: Option<&'a str>,
    pub now: DateTime<Utc>,
}

pub async fn insert_annotation(
    client: &Client,
    annotation: &NewAnnotation<'_>,
) -> Result<AnnotationRow, QueryError> {
    let rows = client
        .query(
            &format!(
                "insert into chart_annotations (id, project_id, start_date, end_date, title, \
                 description, created_by, created_at, updated_at) \
                 values ($1, $2, $3, $4, $5, $6, $7, $8, $8) returning {ANNOTATION_COLUMNS}"
            ),
            &[
                &annotation.id,
                &annotation.project_id,
                &annotation.start_date,
                &annotation.end_date,
                &annotation.title,
                &annotation.description,
                &annotation.created_by,
                &annotation.now,
            ],
        )
        .await?;
    Ok(annotation_row(&rows[0]))
}

pub async fn count_annotations(client: &Client, project_id: &str) -> Result<i64, QueryError> {
    let rows = client
        .query(
            "select count(*)::bigint as n from chart_annotations where project_id = $1",
            &[&project_id],
        )
        .await?;
    Ok(rows.first().map(|row| row.get::<_, i64>("n")).unwrap_or(0))
}

pub struct AnnotationValues<'a> {
    pub start_date: &'a str,
    pub end_date: &'a str,
    pub title: &'a str,
    pub description: Option<&'a str>,
    pub now: DateTime<Utc>,
}

pub async fn update_annotation(
    client: &Client,
    id: &str,
    values: &AnnotationValues<'_>,
) -> Result<AnnotationRow, QueryError> {
    let rows = client
        .query(
            &format!(
                "update chart_annotations set start_date = $2, end_date = $3, title = $4, \
                 description = $5, updated_at = $6 where id = $1 returning {ANNOTATION_COLUMNS}"
            ),
            &[
                &id,
                &values.start_date,
                &values.end_date,
                &values.title,
                &values.description,
                &values.now,
            ],
        )
        .await?;
    Ok(annotation_row(&rows[0]))
}

pub async fn delete_annotation(client: &Client, id: &str) -> Result<bool, QueryError> {
    let deleted = client
        .execute("delete from chart_annotations where id = $1", &[&id])
        .await?;
    Ok(deleted > 0)
}

// ---- Share links ----------------------------------------------------------------------------

/// One `chart_shares` row, with the token a list repeats in its URLs.
#[derive(Debug, Clone, PartialEq)]
pub struct ChartShareRow {
    pub id: String,
    pub project_id: String,
    pub token: String,
    pub chart_name: String,
    pub view: Value,
    pub snapshot: Value,
    pub created_by: Option<String>,
    pub created_at: DateTime<Utc>,
    pub revoked_at: Option<DateTime<Utc>>,
}

fn chart_share_row(row: &Row) -> ChartShareRow {
    ChartShareRow {
        id: row.get("id"),
        project_id: row.get("project_id"),
        token: row.get("token"),
        chart_name: row.get("chart_name"),
        view: row.get("view"),
        snapshot: row.get("snapshot"),
        created_by: row.get("created_by"),
        created_at: row.get("created_at"),
        revoked_at: row.get("revoked_at"),
    }
}

const SHARE_COLUMNS: &str =
    "id, project_id, token, chart_name, view, snapshot, created_by, created_at, revoked_at";

/// A project's active share links, newest first, optionally for one chart (`chart_shares` list).
pub async fn chart_shares(
    client: &Client,
    project_id: &str,
    chart_name: Option<&str>,
) -> Result<Vec<ChartShareRow>, QueryError> {
    let rows = client
        .query(
            &format!(
                "select {SHARE_COLUMNS} from chart_shares where project_id = $1 \
                 and revoked_at is null and ($2::text is null or chart_name = $2) \
                 order by created_at desc limit 200"
            ),
            &[&project_id, &chart_name],
        )
        .await?;
    Ok(rows.iter().map(chart_share_row).collect())
}

pub async fn count_active_chart_shares(
    client: &Client,
    project_id: &str,
) -> Result<i64, QueryError> {
    let rows = client
        .query(
            "select count(*)::bigint as n from chart_shares \
             where project_id = $1 and revoked_at is null",
            &[&project_id],
        )
        .await?;
    Ok(rows.first().map(|row| row.get::<_, i64>("n")).unwrap_or(0))
}

pub struct NewChartShare<'a> {
    pub id: &'a str,
    pub project_id: &'a str,
    pub token: &'a str,
    pub token_hash: &'a str,
    pub chart_name: &'a str,
    pub view: &'a Value,
    pub snapshot: &'a Value,
    pub image: &'a str,
    pub created_by: Option<&'a str>,
    pub now: DateTime<Utc>,
}

pub async fn insert_chart_share(
    client: &Client,
    share: &NewChartShare<'_>,
) -> Result<ChartShareRow, QueryError> {
    let rows = client
        .query(
            &format!(
                "insert into chart_shares (id, project_id, token, token_hash, chart_name, view, \
                 snapshot, image, created_by, created_at) \
                 values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10) returning {SHARE_COLUMNS}"
            ),
            &[
                &share.id,
                &share.project_id,
                &share.token,
                &share.token_hash,
                &share.chart_name,
                &share.view,
                &share.snapshot,
                &share.image,
                &share.created_by,
                &share.now,
            ],
        )
        .await?;
    Ok(chart_share_row(&rows[0]))
}

/// A project's active share link by id, for the revoke route.
pub async fn active_chart_share(
    client: &Client,
    project_id: &str,
    id: &str,
) -> Result<Option<ChartShareRow>, QueryError> {
    let rows = client
        .query(
            &format!(
                "select {SHARE_COLUMNS} from chart_shares \
                 where project_id = $1 and id = $2 and revoked_at is null"
            ),
            &[&project_id, &id],
        )
        .await?;
    Ok(rows.first().map(chart_share_row))
}

pub async fn revoke_chart_share(
    client: &Client,
    id: &str,
    now: DateTime<Utc>,
) -> Result<(), QueryError> {
    client
        .execute(
            "update chart_shares set revoked_at = $2 where id = $1 and revoked_at is null",
            &[&id, &now],
        )
        .await?;
    Ok(())
}

/// A project's name, for the share snapshot's heading.
pub async fn share_project_name(
    client: &Client,
    project_id: &str,
) -> Result<Option<String>, QueryError> {
    let rows = client
        .query("select name from projects where id = $1", &[&project_id])
        .await?;
    Ok(rows.first().map(|row| row.get::<_, String>("name")))
}

// ---- Authors --------------------------------------------------------------------------------

/// A person's name and email, for "Added by".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Author {
    pub id: String,
    pub email: String,
    pub name: Option<String>,
}

pub async fn authors(
    client: &Client,
    ids: &[Option<String>],
) -> Result<HashMap<String, Author>, QueryError> {
    let mut want: Vec<String> = Vec::new();
    for id in ids.iter().flatten() {
        if !want.contains(id) {
            want.push(id.clone());
        }
    }
    if want.is_empty() {
        return Ok(HashMap::new());
    }
    let rows = client
        .query(
            "select id, email, name from users where id = any($1::text[])",
            &[&want],
        )
        .await?;
    Ok(rows
        .into_iter()
        .map(|row| {
            let author = Author {
                id: row.get("id"),
                email: row.get("email"),
                name: row.get("name"),
            };
            (author.id.clone(), author)
        })
        .collect())
}

// ---- Customers behind a chart ----------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CustomerStatus {
    Active,
    Trialing,
    GracePeriod,
    BillingIssue,
    Expired,
    None,
}

impl CustomerStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            CustomerStatus::Active => "active",
            CustomerStatus::Trialing => "trialing",
            CustomerStatus::GracePeriod => "grace_period",
            CustomerStatus::BillingIssue => "billing_issue",
            CustomerStatus::Expired => "expired",
            CustomerStatus::None => "none",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            CustomerStatus::Active => "Active",
            CustomerStatus::Trialing => "Trial",
            CustomerStatus::GracePeriod => "Grace period",
            CustomerStatus::BillingIssue => "Billing issue",
            CustomerStatus::Expired => "Expired",
            CustomerStatus::None => "No subscription",
        }
    }
}

/// App user id (a non-anonymous alias first), first seen, status and latest purchase.
#[derive(Debug, Clone, PartialEq)]
pub struct CustomerInfo {
    pub app_user_id: String,
    pub first_seen: i64,
    pub status: CustomerStatus,
    pub latest: Option<(String, String)>,
}

/// `customerInfo`: one project's customers by id, for the environment's subscriptions.
pub async fn customer_info(
    client: &Client,
    project_id: &str,
    ids: &[String],
    sandbox: bool,
    now: DateTime<Utc>,
) -> Result<HashMap<String, CustomerInfo>, QueryError> {
    let mut out = HashMap::new();
    if ids.is_empty() {
        return Ok(out);
    }
    let customers = client
        .query(
            "select id, original_app_user_id, first_seen from customers \
             where project_id = $1 and id = any($2::text[])",
            &[&project_id, &ids],
        )
        .await?;
    let aliases = client
        .query(
            "select customer_id, app_user_id, created_at from customer_aliases \
             where project_id = $1 and customer_id = any($2::text[]) order by created_at asc",
            &[&project_id, &ids],
        )
        .await?;
    let subs = client
        .query(
            "select customer_id, store, product_identifier, purchase_date, expires_date, \
             grace_period_expires_date, billing_issues_detected_at, period_type, refunded_at \
             from subscriptions where project_id = $1 and customer_id = any($2::text[]) \
             and is_sandbox = $3 and store <> 'promotional'",
            &[&project_id, &ids, &sandbox],
        )
        .await?;
    let ones = client
        .query(
            "select customer_id, store, product_identifier, purchase_date from non_subscriptions \
             where project_id = $1 and customer_id = any($2::text[]) and is_sandbox = $3",
            &[&project_id, &ids, &sandbox],
        )
        .await?;

    let mut named: HashMap<String, String> = HashMap::new();
    for row in &aliases {
        let customer_id: String = row.get("customer_id");
        let app_user_id: String = row.get("app_user_id");
        if !app_user_id.starts_with("$RCAnonymousID:") && !named.contains_key(&customer_id) {
            named.insert(customer_id, app_user_id);
        }
    }
    let mut subs_of: HashMap<String, Vec<&Row>> = HashMap::new();
    for row in &subs {
        subs_of.entry(row.get("customer_id")).or_default().push(row);
    }
    let mut ones_of: HashMap<String, Vec<&Row>> = HashMap::new();
    for row in &ones {
        ones_of.entry(row.get("customer_id")).or_default().push(row);
    }
    let t = now.timestamp_millis();
    for row in &customers {
        let id: String = row.get("id");
        let original: String = row.get("original_app_user_id");
        let first_seen: DateTime<Utc> = row.get("first_seen");
        let mine = subs_of.get(&id).cloned().unwrap_or_default();
        let mut active: Vec<&Row> = mine
            .iter()
            .copied()
            .filter(|sub| {
                let refunded: Option<DateTime<Utc>> = sub.get("refunded_at");
                let expires: Option<DateTime<Utc>> = sub.get("expires_date");
                let grace: Option<DateTime<Utc>> = sub.get("grace_period_expires_date");
                refunded.is_none()
                    && (expires.is_none()
                        || expires.unwrap().timestamp_millis() > t
                        || grace.is_some_and(|grace| grace.timestamp_millis() > t))
            })
            .collect();
        active.sort_by(|a, b| {
            let expires = |sub: &Row| {
                sub.get::<_, Option<DateTime<Utc>>>("expires_date")
                    .map(|date| date.timestamp_millis())
                    .unwrap_or(i64::MAX)
            };
            // `(b.expires ?? Infinity) - (a.expires ?? Infinity)`: latest expiry first, no expiry at
            // the front like Infinity.
            expires(b).cmp(&expires(a))
        });
        let lead = active.first().copied();
        let mut status = if mine.is_empty() {
            CustomerStatus::None
        } else {
            CustomerStatus::Expired
        };
        if let Some(lead) = lead {
            let expires: Option<DateTime<Utc>> = lead.get("expires_date");
            let grace: Option<DateTime<Utc>> = lead.get("grace_period_expires_date");
            let billing: Option<DateTime<Utc>> = lead.get("billing_issues_detected_at");
            let in_grace = grace.is_some_and(|grace| grace.timestamp_millis() > t)
                && expires.is_none_or(|expires| expires.timestamp_millis() <= t);
            let period_type: String = lead.get("period_type");
            status = if in_grace {
                CustomerStatus::GracePeriod
            } else if billing.is_some() {
                CustomerStatus::BillingIssue
            } else if period_type == "trial" {
                CustomerStatus::Trialing
            } else {
                CustomerStatus::Active
            };
        }
        let mut latest: Option<(i64, String, String)> = None;
        for sub in &mine {
            let purchase: DateTime<Utc> = sub.get("purchase_date");
            let candidate = (
                purchase.timestamp_millis(),
                sub.get::<_, String>("store"),
                sub.get::<_, String>("product_identifier"),
            );
            if latest
                .as_ref()
                .is_none_or(|current| candidate.0 > current.0)
            {
                latest = Some(candidate);
            }
        }
        for one in ones_of.get(&id).cloned().unwrap_or_default() {
            let purchase: DateTime<Utc> = one.get("purchase_date");
            let candidate = (
                purchase.timestamp_millis(),
                one.get::<_, String>("store"),
                one.get::<_, String>("product_identifier"),
            );
            if latest
                .as_ref()
                .is_none_or(|current| candidate.0 > current.0)
            {
                latest = Some(candidate);
            }
        }
        out.insert(
            id.clone(),
            CustomerInfo {
                app_user_id: named.get(&id).cloned().unwrap_or(original),
                first_seen: first_seen.timestamp_millis(),
                status,
                latest: latest.map(|(_, store, product)| (store, product)),
            },
        );
    }
    Ok(out)
}
