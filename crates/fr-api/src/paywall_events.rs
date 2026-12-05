//! `forwardPaywallEvents` (`apps/server/src/services/sdk-events.ts`): the paywall events an SDK
//! posts to `POST /v1/events` reach the customer webhooks and partner integrations whose event
//! filter names their type (PAYWALL_IMPRESSION … are opt-in).
//!
//! Only events with the SDK's own id are forwarded; each gets an `events` row whose id is derived
//! from the project and that SDK id ([`forwarded_id`]), so a batch the SDK sends again finds its
//! rows already there and queues nothing twice. The event body is the webhook shape (id, type,
//! event_timestamp_ms, app_id, app_user_id, original_app_user_id, aliases, environment, store,
//! the paywall fields, sdk/platform version, subscriber_attributes) with no transaction, price or
//! revenue. One query decides whether anything in the project wants paywall events at all.
//!
//! Like the TypeScript (`deps.defer`), it runs after the response: `POST /v1/events` queues it as
//! deferred work (`crate::deferred`) with its own connection, and it never fails the batch: every
//! error is logged and swallowed.

use std::collections::{BTreeSet, HashMap};

use chrono::{DateTime, Utc};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use fr_db::Executor;
use fr_db::models::QueryError;
use fr_db::rest_v1::SdkEventRow;

use crate::webhook_delivery::integration_delivery::common::PAYWALL_EVENT_FIELDS;

/// The request a batch came with.
pub(crate) struct Batch<'a> {
    pub project_id: &'a str,
    pub app_id: Option<&'a str>,
    pub app_type: Option<&'a str>,
    pub now: DateTime<Utc>,
}

/// SDK type (`paywall_impression`) → webhook type (`PAYWALL_IMPRESSION`).
fn paywall_type(sdk_type: &str) -> Option<&'static str> {
    fr_core::PAYWALL_WEBHOOK_TYPES
        .iter()
        .copied()
        .find(|kind| kind.to_ascii_lowercase() == sdk_type)
}

/// `forwardedId`: a UUID from SHA-256(`paywall-event:<project>:<sdk id>`), version nibble 5,
/// RFC 4122 variant, upper case.
pub(crate) fn forwarded_id(project_id: &str, sdk_id: &str) -> String {
    let mut digest: [u8; 32] =
        Sha256::digest(format!("paywall-event:{project_id}:{sdk_id}").as_bytes()).into();
    digest[6] = (digest[6] & 0x0f) | 0x50;
    digest[8] = (digest[8] & 0x3f) | 0x80;
    let hex: String = digest[..16]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    )
    .to_uppercase()
}

/// `scalar(v)`: strings, numbers and booleans only.
fn scalar(value: &Value) -> Option<&Value> {
    match value {
        Value::String(_) | Value::Number(_) | Value::Bool(_) => Some(value),
        _ => None,
    }
}

struct CustomerFacts {
    original_app_user_id: String,
    sdk_version: Option<String>,
    platform_version: Option<String>,
    aliases: Vec<String>,
    attributes: Map<String, Value>,
}

/// `forwardPaywallEvents(db, opts, rows)`: `rows` are the stored SDK events that carried the
/// SDK's own id; `customer_ids` maps each app user id of the batch to its customer.
pub(crate) async fn forward(
    client: &fr_db::Client,
    batch: &Batch<'_>,
    rows: &[&SdkEventRow],
    customer_ids: &HashMap<String, String>,
) {
    if let Err(error) = forward_rows(client, batch, rows, customer_ids).await {
        eprintln!("Forwarding paywall events failed: {error}");
    }
}

async fn forward_rows(
    client: &fr_db::Client,
    batch: &Batch<'_>,
    rows: &[&SdkEventRow],
    customer_ids: &HashMap<String, String>,
) -> Result<(), QueryError> {
    let candidates: Vec<(&SdkEventRow, &'static str)> = rows
        .iter()
        .filter_map(|row| paywall_type(&row.event_type).map(|kind| (*row, kind)))
        .collect();
    if candidates.is_empty() {
        return Ok(());
    }
    let mut wanted = BTreeSet::new();
    for hook in fr_db::webhooks::webhooks(client, batch.project_id).await? {
        if hook.enabled {
            wanted.extend(hook.event_types.unwrap_or_default());
        }
    }
    for integration in
        fr_db::integration_delivery::enabled_integrations(client, batch.project_id).await?
    {
        wanted.extend(integration.event_types.unwrap_or_default());
    }
    let todo: Vec<(&SdkEventRow, &'static str)> = candidates
        .into_iter()
        .filter(|(_, kind)| wanted.contains(*kind))
        .collect();
    if todo.is_empty() {
        return Ok(());
    }

    let customer_of = |row: &SdkEventRow| {
        row.app_user_id
            .as_ref()
            .and_then(|app_user_id| customer_ids.get(app_user_id))
            .cloned()
    };
    let mut customers: HashMap<String, CustomerFacts> = HashMap::new();
    for (row, _) in &todo {
        let Some(customer_id) = customer_of(row) else {
            continue;
        };
        if customers.contains_key(&customer_id) {
            continue;
        }
        let Some(found) = client
            .query_opt(
                "select original_app_user_id, last_seen_sdk_version, last_seen_platform_version \
                 from customers where id = $1",
                &[&customer_id],
            )
            .await?
        else {
            continue;
        };
        let mut attributes = Map::new();
        for attribute in fr_db::models::attributes_for(client, &customer_id).await? {
            attributes.insert(
                attribute.key,
                json!({ "value": attribute.value, "updated_at_ms": attribute.updated_at_ms }),
            );
        }
        customers.insert(
            customer_id.clone(),
            CustomerFacts {
                original_app_user_id: found.get("original_app_user_id"),
                sdk_version: found.get("last_seen_sdk_version"),
                platform_version: found.get("last_seen_platform_version"),
                aliases: fr_db::models::aliases_of(client, &customer_id).await?,
                attributes,
            },
        );
    }
    let mut names: HashMap<String, Option<String>> = HashMap::new();
    let store = batch.app_type.map(str::to_uppercase);

    for (row, kind) in todo {
        let customer_id = customer_of(row);
        let customer = customer_id.as_ref().and_then(|id| customers.get(id));
        // The SDK nests the placement and targeting under presented_offering_context; webhooks and
        // integrations get them flat.
        let payload = row.payload.as_object().cloned().unwrap_or_default();
        let mut fields = match payload.get("presented_offering_context") {
            Some(Value::Object(context)) => context.clone(),
            _ => Map::new(),
        };
        for (key, value) in &payload {
            if !value.is_null() {
                fields.insert(key.clone(), value.clone());
            }
        }
        if let Some(Value::String(paywall_id)) = fields.get("paywall_id").cloned() {
            if !names.contains_key(&paywall_id) {
                let name = client
                    .query_opt(
                        "select name from paywalls where project_id = $1 and id = $2",
                        &[&batch.project_id, &paywall_id],
                    )
                    .await?
                    .map(|found| found.get::<_, String>("name"));
                names.insert(paywall_id.clone(), name);
            }
            if let Some(Some(name)) = names.get(&paywall_id)
                && !name.is_empty()
            {
                fields.insert("paywall_name".to_owned(), json!(name));
            }
        }
        let id = forwarded_id(batch.project_id, &row.id);
        let environment = if row.is_sandbox {
            "SANDBOX"
        } else {
            "PRODUCTION"
        };
        let mut event = Map::new();
        event.insert("id".to_owned(), json!(id));
        event.insert("type".to_owned(), json!(kind));
        event.insert(
            "event_timestamp_ms".to_owned(),
            json!(row.occurred_at.timestamp_millis()),
        );
        event.insert("app_id".to_owned(), json!(batch.app_id));
        event.insert("app_user_id".to_owned(), json!(row.app_user_id));
        event.insert(
            "original_app_user_id".to_owned(),
            match customer {
                Some(customer) => json!(customer.original_app_user_id),
                None => json!(row.app_user_id),
            },
        );
        let aliases: Vec<String> = match (&customer_id, customer, &row.app_user_id) {
            (Some(_), Some(customer), _) => customer.aliases.clone(),
            (Some(_), None, _) => Vec::new(),
            (None, _, Some(app_user_id)) => vec![app_user_id.clone()],
            (None, _, None) => Vec::new(),
        };
        event.insert("aliases".to_owned(), json!(aliases));
        event.insert("environment".to_owned(), json!(environment));
        event.insert("store".to_owned(), json!(store));
        for key in PAYWALL_EVENT_FIELDS {
            if let Some(value) = fields.get(key).and_then(scalar) {
                event.insert(key.to_owned(), value.clone());
            }
        }
        if let Some(version) = customer
            .and_then(|customer| customer.sdk_version.as_deref())
            .filter(|version| !version.is_empty())
        {
            event.insert("sdk_version".to_owned(), json!(version));
        }
        if let Some(version) = customer
            .and_then(|customer| customer.platform_version.as_deref())
            .filter(|version| !version.is_empty())
        {
            event.insert("platform_version".to_owned(), json!(version));
        }
        event.insert(
            "subscriber_attributes".to_owned(),
            Value::Object(
                customer
                    .map(|customer| customer.attributes.clone())
                    .unwrap_or_default(),
            ),
        );
        if let Err(error) = forward_one(
            client,
            batch,
            row,
            kind,
            &id,
            environment,
            customer_id,
            &event,
        )
        .await
        {
            eprintln!("Forwarding paywall event {} failed: {error}", row.id);
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn forward_one(
    client: &fr_db::Client,
    batch: &Batch<'_>,
    row: &SdkEventRow,
    kind: &str,
    id: &str,
    environment: &str,
    customer_id: Option<String>,
    event: &Map<String, Value>,
) -> Result<(), QueryError> {
    let environment_column = environment.to_lowercase();
    let payload = json!({ "api_version": "1.0", "event": Value::Object(event.clone()) });
    let inserted = client
        .query_opt(
            "insert into events (id, project_id, customer_id, type, environment, app_id, payload, \
             event_timestamp_ms, created_at) \
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9) on conflict do nothing returning id",
            &[
                &id,
                &batch.project_id,
                &customer_id,
                &kind,
                &environment_column,
                &batch.app_id,
                &payload,
                &row.occurred_at.timestamp_millis(),
                &batch.now,
            ],
        )
        .await?;
    if inserted.is_none() {
        return Ok(());
    }
    crate::event_queue::queue_deliveries(
        client,
        &crate::event_queue::RecordedEvent {
            project_id: batch.project_id,
            event_id: id,
            event_type: kind,
            environment,
            app_id: batch.app_id,
            now: batch.now,
            event,
        },
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forwarded_ids_are_stable_version_5_uuids() {
        let id = forwarded_id("proj1", "E1");
        assert_eq!(id, forwarded_id("proj1", "E1"));
        assert_ne!(id, forwarded_id("proj2", "E1"));
        let parts: Vec<&str> = id.split('-').collect();
        assert_eq!(
            parts.iter().map(|part| part.len()).collect::<Vec<_>>(),
            [8, 4, 4, 4, 12]
        );
        assert!(parts[2].starts_with('5'));
        assert!(matches!(&parts[3][..1], "8" | "9" | "A" | "B"));
        assert_eq!(id, id.to_uppercase());
    }

    #[test]
    fn paywall_types_map_from_the_sdk_names() {
        assert_eq!(
            paywall_type("paywall_impression"),
            Some("PAYWALL_IMPRESSION")
        );
        assert_eq!(paywall_type("customer_center_impression"), None);
    }
}
