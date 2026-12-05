//! SUBSCRIBER_ALIAS (`recordSubscriberAlias`, `apps/server/src/services/events.ts`): a new app user
//! id joined an existing customer (logIn onto an anonymous customer, a merge of a receipt's owners,
//! the alias call). The event carries the common fields RevenueCat sends on every event plus
//! `original_app_user_id` and, when the customer is enrolled in experiments, `experiments`; it is
//! recorded in the customer's history and delivered only where a webhook or integration names the
//! type (an opt-in event type, `fr_db::webhooks`).

use chrono::{DateTime, Utc};
use serde_json::{Map, Value, json};

use fr_db::models::QueryError;

/// `recordSubscriberAlias(db, { projectId, appId, customerId, appUserId, sandbox, now })`.
/// Nothing is recorded when the customer no longer exists.
pub(crate) async fn record_subscriber_alias(
    client: &fr_db::Client,
    project_id: &str,
    app_id: Option<&str>,
    customer_id: &str,
    app_user_id: &str,
    sandbox: bool,
    now: DateTime<Utc>,
) -> Result<(), QueryError> {
    let Some(customer) = fr_db::models::customer_by_id(client, customer_id).await? else {
        return Ok(());
    };
    let enrolled = fr_db::experiments::enrollments_of(client, &customer.id).await?;
    let mut subscriber_attributes = Map::new();
    for attribute in fr_db::models::attributes_for(client, &customer.id).await? {
        subscriber_attributes.insert(
            attribute.key,
            json!({ "value": attribute.value, "updated_at_ms": attribute.updated_at_ms }),
        );
    }
    let id = fr_db::purchases::new_event_id(client).await?;
    let aliases = fr_db::models::aliases_of(client, &customer.id).await?;
    // `recordRawEvent`'s default shape: the fields, then the common ones.
    let mut event = Map::new();
    event.insert(
        "original_app_user_id".to_owned(),
        json!(customer.original_app_user_id),
    );
    if !enrolled.is_empty() {
        event.insert("experiments".to_owned(), Value::Array(enrolled));
    }
    event.insert("aliases".to_owned(), json!(aliases));
    event.insert("app_id".to_owned(), json!(app_id));
    event.insert("app_user_id".to_owned(), json!(app_user_id));
    event.insert(
        "event_timestamp_ms".to_owned(),
        json!(now.timestamp_millis()),
    );
    event.insert(
        "subscriber_attributes".to_owned(),
        Value::Object(subscriber_attributes),
    );
    event.insert("type".to_owned(), json!("SUBSCRIBER_ALIAS"));
    event.insert("id".to_owned(), json!(id));
    let environment = if sandbox { "sandbox" } else { "production" };
    let created_at = fr_db::purchases::event_created_at(client, &customer.id, now).await?;
    fr_db::purchases::insert_event(
        client,
        &fr_db::purchases::EventValues {
            id: id.clone(),
            project_id: project_id.to_owned(),
            customer_id: customer.id.clone(),
            event_type: "SUBSCRIBER_ALIAS".to_owned(),
            environment: environment.to_owned(),
            app_id: app_id.map(str::to_owned),
            payload: json!({ "api_version": "1.0", "event": Value::Object(event.clone()) }),
            event_timestamp_ms: now.timestamp_millis(),
            created_at,
        },
    )
    .await?;
    crate::event_queue::queue_deliveries(
        client,
        &crate::event_queue::RecordedEvent {
            project_id,
            event_id: &id,
            event_type: "SUBSCRIBER_ALIAS",
            environment,
            app_id,
            now,
            event: &event,
        },
    )
    .await
}
