//! Reads and writes behind the third-party integration routes (`integrations/partners.ts`): the
//! `integrations` rows and their `integration_deliveries` log.
//!
//! Sources, ported literally:
//! - `apps/server/src/routes/v2/partner-integrations.ts` (the list, create, update, delete and test
//!   routes, the delivery log, one delivery, retry and replay);
//! - `apps/server/src/services/integrations/deliver.ts` (`requeueIntegrationDelivery`);
//! - `packages/db/src/schema.ts` (`integrations`, `integration_deliveries`).
//!
//! Rows are the database shape; `fr-api`'s `integrations_partners` module maps them onto the v2
//! JSON (`integration`, `integration_delivery`, `integration_replay`) and validates settings
//! against the catalogue.
//!
//! Pagination follows the TypeScript: the integration list loads the whole project and pages in
//! memory; the delivery log pages in SQL on `(created_at, id)` descending with a cursor row looked
//! up first, so an unknown `starting_after` is a parameter error rather than the end of the log.

use crate::db::Row;
use chrono::{DateTime, Utc};
use serde_json::Value;

use crate::client::Client;
use crate::models::QueryError;

use crate::db::Executor;
use crate::db::Param;
/// One row of `integrations`, every column `integrationShape` reads.
#[derive(Debug, Clone, PartialEq)]
pub struct IntegrationRow {
    pub id: String,
    pub project_id: String,
    pub kind: String,
    pub name: String,
    pub enabled: bool,
    pub environment: String,
    pub app_id: Option<String>,
    pub event_types: Option<Vec<String>>,
    pub settings: Value,
    /// The sealed map, never returned by the API.
    pub secrets: Option<String>,
    pub secret_hints: Value,
    pub event_names: Value,
    pub consecutive_failures: i32,
    pub failed_deliveries_in_row: i32,
    pub last_error: Option<String>,
    pub last_delivered_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: Option<DateTime<Utc>>,
}

/// The `integrations` columns every read returns.
const INTEGRATION_COLUMNS: &str = "id, project_id, kind, name, enabled, environment, app_id, \
                                   event_types, settings, secrets, secret_hints, event_names, \
                                   consecutive_failures, failed_deliveries_in_row, last_error, \
                                   last_delivered_at, created_at, updated_at";

fn integration_row(row: &Row) -> Result<IntegrationRow, QueryError> {
    let event_types: Option<Value> = row.get("event_types");
    let event_types = match event_types {
        None | Some(Value::Null) => None,
        Some(value) => Some(
            serde_json::from_value(value).map_err(|source| QueryError::Json {
                table: "integrations",
                column: "event_types",
                source,
            })?,
        ),
    };
    Ok(IntegrationRow {
        id: row.get("id"),
        project_id: row.get("project_id"),
        kind: row.get("kind"),
        name: row.get("name"),
        enabled: row.get("enabled"),
        environment: row.get("environment"),
        app_id: row.get("app_id"),
        event_types,
        settings: row.get("settings"),
        secrets: row.get("secrets"),
        secret_hints: row.get("secret_hints"),
        event_names: row.get("event_names"),
        consecutive_failures: row.get("consecutive_failures"),
        failed_deliveries_in_row: row.get("failed_deliveries_in_row"),
        last_error: row.get("last_error"),
        last_delivered_at: row.get("last_delivered_at"),
        created_at: row.get("created_at"),
        updated_at: row.get("updated_at"),
    })
}

/// One new `integrations` row (`POST …/integrations/partners`).
#[derive(Debug, Clone)]
pub struct NewIntegration<'a> {
    pub id: &'a str,
    pub project_id: &'a str,
    pub kind: &'a str,
    pub name: &'a str,
    pub enabled: bool,
    pub environment: &'a str,
    pub app_id: Option<&'a str>,
    /// Already upper-cased by the route; `None` is SQL `NULL` (every event).
    pub event_types: Option<&'a [String]>,
    pub settings: &'a Value,
    pub secrets: Option<&'a str>,
    pub secret_hints: &'a Value,
    pub event_names: &'a Value,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// The columns `POST …/:id` may touch. `None` means "leave it alone"; the nested `Option`s are for
/// the nullable columns, where `Some(None)` clears them.
#[derive(Debug, Clone, Default)]
pub struct IntegrationUpdate<'a> {
    pub name: Option<&'a str>,
    pub enabled: Option<bool>,
    pub environment: Option<&'a str>,
    pub app_id: Option<Option<&'a str>>,
    /// `Some(None)` clears the filter (SQL `NULL`), `Some(Some(…))` replaces it.
    pub event_types: Option<Option<&'a [String]>>,
    pub event_names: Option<&'a Value>,
    /// The merged settings, always written (the TypeScript always sets `settings`).
    pub settings: &'a Value,
    /// The re-sealed map and its hints, always written.
    pub secrets: Option<&'a str>,
    pub secret_hints: &'a Value,
    pub updated_at: DateTime<Utc>,
}

/// `GET …/integrations/partners`: every integration of the project, in creation order.
pub async fn list(client: &Client, project_id: &str) -> Result<Vec<IntegrationRow>, QueryError> {
    let rows = client
        .query(
            &format!(
                "select {INTEGRATION_COLUMNS} from integrations where project_id = $1 \
                 order by created_at, id"
            ),
            &[&project_id],
        )
        .await?;
    rows.iter().map(integration_row).collect()
}

/// `find(projectId, id)`: one integration of the project, or `None`.
pub async fn find(
    client: &Client,
    project_id: &str,
    id: &str,
) -> Result<Option<IntegrationRow>, QueryError> {
    let row = client
        .query_opt(
            &format!(
                "select {INTEGRATION_COLUMNS} from integrations \
                 where project_id = $1 and id = $2 limit 1"
            ),
            &[&project_id, &id],
        )
        .await?;
    row.as_ref().map(integration_row).transpose()
}

/// `db.insert(schema.integrations).values({…}).returning()`.
pub async fn insert(
    client: &Client,
    integration: &NewIntegration<'_>,
) -> Result<IntegrationRow, QueryError> {
    let event_types = integration
        .event_types
        .map(|types| Value::from(types.to_vec()));
    let row = client
        .query_one(
            &format!(
                "insert into integrations (id, project_id, kind, name, enabled, environment, \
                 app_id, event_types, settings, secrets, secret_hints, event_names, created_at, \
                 updated_at) values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14) \
                 returning {INTEGRATION_COLUMNS}"
            ),
            &[
                &integration.id,
                &integration.project_id,
                &integration.kind,
                &integration.name,
                &integration.enabled,
                &integration.environment,
                &integration.app_id,
                &event_types,
                &integration.settings,
                &integration.secrets,
                &integration.secret_hints,
                &integration.event_names,
                &integration.created_at,
                &integration.updated_at,
            ],
        )
        .await?;
    integration_row(&row)
}

/// `db.update(schema.integrations).set({…}).returning()`: `settings`, `secrets` and `secret_hints`
/// are always written; the other members only when `Some` names them. Re-enabling clears the
/// failure counters.
pub async fn update(
    client: &Client,
    project_id: &str,
    id: &str,
    update: &IntegrationUpdate<'_>,
) -> Result<Option<IntegrationRow>, QueryError> {
    let event_types: Option<Value> = update
        .event_types
        .as_ref()
        .and_then(|types| types.as_ref().map(|types| Value::from(types.to_vec())));
    let event_types_bind: Option<&Option<Value>> =
        update.event_types.as_ref().map(|_| &event_types);
    let name = update.name;
    let enabled = update.enabled;
    let environment = update.environment;
    let app_id = update.app_id;
    let event_names = update.event_names;
    let settings = update.settings;
    let secrets = update.secrets;
    let secret_hints = update.secret_hints;
    let updated_at = update.updated_at;

    let mut sets: Vec<String> = Vec::new();
    let mut params: Vec<&dyn Param> = Vec::new();
    if name.is_some() {
        params.push(&name);
        sets.push(format!("name = ${}", params.len()));
    }
    if enabled.is_some() {
        params.push(&enabled);
        sets.push(format!("enabled = ${}", params.len()));
        if enabled == Some(true) {
            sets.push("consecutive_failures = 0".to_owned());
            sets.push("failed_deliveries_in_row = 0".to_owned());
        }
    }
    if environment.is_some() {
        params.push(&environment);
        sets.push(format!("environment = ${}", params.len()));
    }
    if let Some(app_id) = app_id.as_ref() {
        params.push(app_id);
        sets.push(format!("app_id = ${}", params.len()));
    }
    if let Some(bind) = event_types_bind.as_ref() {
        params.push(bind);
        sets.push(format!("event_types = ${}", params.len()));
    }
    if let Some(event_names) = event_names.as_ref() {
        params.push(event_names);
        sets.push(format!("event_names = ${}", params.len()));
    }
    params.push(&settings);
    sets.push(format!("settings = ${}", params.len()));
    params.push(&secrets);
    sets.push(format!("secrets = ${}", params.len()));
    params.push(&secret_hints);
    sets.push(format!("secret_hints = ${}", params.len()));
    params.push(&updated_at);
    sets.push(format!("updated_at = ${}", params.len()));
    params.push(&project_id);
    let project = params.len();
    params.push(&id);
    let integration_id = params.len();
    let row = client
        .query_opt(
            &format!(
                "update integrations set {} where project_id = ${project} and id = ${integration_id} \
                 returning {INTEGRATION_COLUMNS}",
                sets.join(", ")
            ),
            &params,
        )
        .await?;
    row.as_ref().map(integration_row).transpose()
}

/// `db.delete(schema.integrations)`: queued deliveries go with it (the foreign key cascades).
pub async fn delete(client: &Client, project_id: &str, id: &str) -> Result<u64, QueryError> {
    Ok(client
        .execute(
            "delete from integrations where project_id = $1 and id = $2",
            &[&project_id, &id],
        )
        .await?)
}

// ---- Deliveries -----------------------------------------------------------------------------

/// One row of `integration_deliveries` joined with its event's type.
#[derive(Debug, Clone, PartialEq)]
pub struct IntegrationDeliveryRow {
    pub id: String,
    pub integration_id: String,
    pub event_id: String,
    pub event_type: String,
    pub status: String,
    pub attempts: i32,
    pub sent_as: Option<String>,
    pub next_attempt_at: DateTime<Utc>,
    pub request: Option<String>,
    pub request_body: Option<String>,
    pub response_status: Option<i32>,
    pub response_ms: Option<i32>,
    pub response_body: Option<String>,
    pub last_error: Option<String>,
    pub attempt_log: Value,
    pub created_at: DateTime<Utc>,
}

const DELIVERY_COLUMNS: &str = "d.id, d.integration_id, d.event_id, d.status, d.attempts, \
                                 d.sent_as, d.next_attempt_at, d.request, d.request_body, \
                                 d.response_status, d.response_ms, d.response_body, d.last_error, \
                                 d.attempt_log, d.created_at, e.type as event_type";

fn delivery_row(row: &Row) -> IntegrationDeliveryRow {
    IntegrationDeliveryRow {
        id: row.get("id"),
        integration_id: row.get("integration_id"),
        event_id: row.get("event_id"),
        event_type: row.get("event_type"),
        status: row.get("status"),
        attempts: row.get("attempts"),
        sent_as: row.get("sent_as"),
        next_attempt_at: row.get("next_attempt_at"),
        request: row.get("request"),
        request_body: row.get("request_body"),
        response_status: row.get("response_status"),
        response_ms: row.get("response_ms"),
        response_body: row.get("response_body"),
        last_error: row.get("last_error"),
        attempt_log: row.get("attempt_log"),
        created_at: row.get("created_at"),
    }
}

/// A `TEST` event's queued delivery: the insert's `returning` row.
#[derive(Debug, Clone, PartialEq)]
pub struct QueuedDelivery {
    pub id: String,
    pub integration_id: String,
    pub event_id: String,
    pub status: String,
    pub attempts: i32,
    pub next_attempt_at: DateTime<Utc>,
    pub created_at: DateTime<Utc>,
}

/// The `starting_after` row: the keyset is `(created_at, id)` descending.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeliveryCursor {
    pub created_at: DateTime<Utc>,
    pub id: String,
}

/// The delivery log's validated filters: `status` is one of the API statuses, or `None` for all.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DeliveryFilter<'a> {
    pub status: Option<&'a str>,
}

/// `GET …/integrations/partners/:id/deliveries`, one page. `status=pending` also returns the
/// deliveries a job run is sending (`sending`), like the TypeScript.
pub async fn deliveries(
    client: &Client,
    integration_id: &str,
    filter: DeliveryFilter<'_>,
    after: Option<&DeliveryCursor>,
    limit: usize,
) -> Result<Vec<IntegrationDeliveryRow>, QueryError> {
    let mut params: Vec<&dyn Param> = vec![&integration_id];
    let mut conds = vec!["d.integration_id = $1".to_owned()];
    let pending = filter.status == Some("pending");
    if filter.status.is_some() {
        if pending {
            conds.push("d.status in ('pending', 'sending')".to_owned());
        } else {
            params.push(&filter.status);
            conds.push(format!("d.status = ${}", params.len()));
        }
    }
    let after_at = after.map(|cursor| cursor.created_at);
    let after_id = after.map(|cursor| cursor.id.as_str());
    if after.is_some() {
        params.push(&after_at);
        let at = params.len();
        params.push(&after_id);
        let id = params.len();
        conds.push(format!("(d.created_at, d.id) < (${at}, ${id})"));
    }
    let limit = i64::try_from(limit.saturating_add(1)).unwrap_or(i64::MAX);
    params.push(&limit);
    let sql = format!(
        "select {DELIVERY_COLUMNS} from integration_deliveries d \
         join events e on e.id = d.event_id where {} \
         order by d.created_at desc, d.id desc limit ${}",
        conds.join(" and "),
        params.len()
    );
    let rows = client.query(&sql, &params).await?;
    Ok(rows.iter().map(delivery_row).collect())
}

/// The `starting_after` row of one integration's log, or `None` when that id is not a delivery of it.
pub async fn delivery_cursor(
    client: &Client,
    integration_id: &str,
    id: &str,
) -> Result<Option<DeliveryCursor>, QueryError> {
    let row = client
        .query_opt(
            "select created_at, id from integration_deliveries \
             where integration_id = $1 and id = $2 limit 1",
            &[&integration_id, &id],
        )
        .await?;
    Ok(row.map(|row| DeliveryCursor {
        created_at: row.get("created_at"),
        id: row.get("id"),
    }))
}

/// One delivery of one integration (the test route's first answer, the retry route's read and the
/// detail route's row).
pub async fn delivery(
    client: &Client,
    integration_id: &str,
    delivery_id: &str,
) -> Result<Option<IntegrationDeliveryRow>, QueryError> {
    let row = client
        .query_opt(
            &format!(
                "select {DELIVERY_COLUMNS} from integration_deliveries d \
                 join events e on e.id = d.event_id \
                 where d.integration_id = $1 and d.id = $2 limit 1"
            ),
            &[&integration_id, &delivery_id],
        )
        .await?;
    Ok(row.as_ref().map(delivery_row))
}

/// The delivery a `TEST` event queued (`POST …/:id/test`), joined with the event's type.
pub async fn delivery_with_type(
    client: &Client,
    delivery_id: &str,
) -> Result<Option<IntegrationDeliveryRow>, QueryError> {
    let row = client
        .query_opt(
            &format!(
                "select {DELIVERY_COLUMNS} from integration_deliveries d \
                 join events e on e.id = d.event_id where d.id = $1 limit 1"
            ),
            &[&delivery_id],
        )
        .await?;
    Ok(row.as_ref().map(delivery_row))
}

/// `db.insert(schema.integrationDeliveries).values({…}).returning()`.
pub async fn insert_pending_delivery(
    client: &Client,
    id: &str,
    integration_id: &str,
    event_id: &str,
    next_attempt_at: DateTime<Utc>,
    created_at: DateTime<Utc>,
) -> Result<QueuedDelivery, QueryError> {
    let row = client
        .query_one(
            "insert into integration_deliveries (id, integration_id, event_id, next_attempt_at, \
             created_at) values ($1, $2, $3, $4, $5) \
             returning id, integration_id, event_id, status, attempts, next_attempt_at, created_at",
            &[
                &id,
                &integration_id,
                &event_id,
                &next_attempt_at,
                &created_at,
            ],
        )
        .await?;
    Ok(QueuedDelivery {
        id: row.get("id"),
        integration_id: row.get("integration_id"),
        event_id: row.get("event_id"),
        status: row.get("status"),
        attempts: row.get("attempts"),
        next_attempt_at: row.get("next_attempt_at"),
        created_at: row.get("created_at"),
    })
}

/// `requeueIntegrationDelivery`: queue it now with a fresh retry schedule, unless a job run is
/// sending it under a live lease. False then (the route answers 409).
pub async fn requeue(
    client: &Client,
    delivery_id: &str,
    now: DateTime<Utc>,
) -> Result<bool, QueryError> {
    let rows = client
        .execute(
            "update integration_deliveries set status = 'pending', next_attempt_at = $2, \
             attempts = 0 where id = $1 and (status <> 'sending' or next_attempt_at <= $2)",
            &[&delivery_id, &now],
        )
        .await?;
    Ok(rows > 0)
}

/// `POST …/actions/replay`: every delivery of the integration with one of the statuses, within the
/// optional window, starts a fresh retry schedule. Answers how many were queued.
pub async fn replay(
    client: &Client,
    integration_id: &str,
    statuses: &[&str],
    since: Option<DateTime<Utc>>,
    until: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
) -> Result<u64, QueryError> {
    let statuses: Vec<String> = statuses.iter().map(|status| (*status).to_owned()).collect();
    let mut params: Vec<&dyn Param> = vec![&integration_id, &statuses];
    let mut conds = vec![
        "integration_id = $1".to_owned(),
        "status = any($2)".to_owned(),
    ];
    if let Some(since) = since.as_ref() {
        params.push(since);
        conds.push(format!("created_at >= ${}", params.len()));
    }
    if let Some(until) = until.as_ref() {
        params.push(until);
        conds.push(format!("created_at <= ${}", params.len()));
    }
    params.push(&now);
    let sql = format!(
        "update integration_deliveries set status = 'pending', next_attempt_at = ${}, \
         attempts = 0 where {}",
        params.len(),
        conds.join(" and ")
    );
    Ok(client.execute(&sql, &params).await?)
}

/// `db.insert(schema.events).values({…})` for the integration test route's `TEST` event, whose
/// customer is the one an `app_user_id` named (null for the anonymous one).
#[derive(Debug, Clone)]
pub struct NewTestEvent<'a> {
    pub id: &'a str,
    pub project_id: &'a str,
    pub customer_id: Option<&'a str>,
    pub app_id: Option<&'a str>,
    /// Lower case (`"sandbox"` / `"production"`), the column's form.
    pub environment: &'a str,
    pub payload: &'a Value,
    pub event_timestamp_ms: i64,
    pub created_at: DateTime<Utc>,
}

/// Inserts the `TEST` event the test route queues to its integration.
pub async fn insert_test_event(
    client: &Client,
    event: &NewTestEvent<'_>,
) -> Result<(), QueryError> {
    client
        .execute(
            "insert into events (id, project_id, customer_id, type, environment, app_id, payload, \
             event_timestamp_ms, created_at) values ($1, $2, $3, 'TEST', $4, $5, $6, $7, $8)",
            &[
                &event.id,
                &event.project_id,
                &event.customer_id,
                &event.environment,
                &event.app_id,
                &event.payload,
                &event.event_timestamp_ms,
                &event.created_at,
            ],
        )
        .await?;
    Ok(())
}
