//! `queueDeliveries` (`apps/server/src/services/events.ts`): every recorded `events` row is queued
//! to each enabled customer webhook whose filters match, and to each enabled partner integration
//! that sends the type.
//!
//! The webhook half ([`fr_db::webhooks::queue_event_deliveries`]) fails the caller like the
//! TypeScript's `await db.insert(...)` does (a purchase answers 5xx and the SDK retries); the
//! integration half is best-effort ("Integrations are never allowed to fail the purchase or webhook
//! path that recorded the event"). The delivery ticks and the post-response kick
//! (`crate::kick`) send what is queued here.

use chrono::{DateTime, Utc};
use serde_json::{Map, Value};

use fr_db::models::QueryError;

use crate::webhook_delivery::integration_delivery::{
    QueueInput, queue_deliveries as queue_integrations,
};

/// One recorded event, as `queueDeliveries` receives it.
pub(crate) struct RecordedEvent<'a> {
    pub project_id: &'a str,
    pub event_id: &'a str,
    pub event_type: &'a str,
    /// `sandbox` or `production`, the `events.environment` column (any case is accepted).
    pub environment: &'a str,
    pub app_id: Option<&'a str>,
    pub now: DateTime<Utc>,
    /// The stored `event` body (`payload.event`), which integrations map onto their own shape.
    pub event: &'a Map<String, Value>,
}

/// `queueDeliveries(db, projectId, eventId, type, environment, appId, now, event)`.
pub(crate) async fn queue_deliveries(
    client: &fr_db::Client,
    recorded: &RecordedEvent<'_>,
) -> Result<(), QueryError> {
    let environment = recorded.environment.to_ascii_lowercase();
    fr_db::webhooks::queue_event_deliveries(
        client,
        &fr_db::webhooks::EventToQueue {
            project_id: recorded.project_id,
            event_id: recorded.event_id,
            event_type: recorded.event_type,
            environment: &environment,
            app_id: recorded.app_id,
            now: recorded.now,
        },
    )
    .await?;
    if let Err(error) = queue_integrations(
        client,
        &QueueInput {
            project_id: recorded.project_id,
            event_id: recorded.event_id,
            event_type: recorded.event_type,
            environment: &environment,
            app_id: recorded.app_id,
            event: recorded.event,
            now: recorded.now,
        },
    )
    .await
    {
        eprintln!(
            "integration fan-out for event {} failed: {error}",
            recorded.event_id
        );
    }
    Ok(())
}

/// The integration half alone, for an event whose webhook half `fr-db` already queued
/// (EXPERIMENT_ENROLLMENT, recorded inside `fr_db::experiments::resolve_offerings`). Best-effort
/// like [`queue_deliveries`].
pub(crate) async fn queue_integration_deliveries(
    client: &fr_db::Client,
    project_id: &str,
    enrollment: &fr_db::experiments::RecordedEnrollment,
    now: DateTime<Utc>,
) {
    if let Err(error) = queue_integrations(
        client,
        &QueueInput {
            project_id,
            event_id: &enrollment.event_id,
            event_type: "EXPERIMENT_ENROLLMENT",
            environment: enrollment.environment,
            app_id: None,
            event: &enrollment.event,
            now,
        },
    )
    .await
    {
        eprintln!(
            "integration fan-out for event {} failed: {error}",
            enrollment.event_id
        );
    }
}
