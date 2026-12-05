//! `grantForPurchase` (`apps/server/src/services/virtual-currencies.ts`): a purchase, renewal or
//! trial start credits the in-app currencies whose product grants name the product, and records a
//! VIRTUAL_CURRENCY_TRANSACTION event (queued to webhooks and integrations like every event).
//!
//! The store transaction id is the ledger's idempotency key (`vc_tx_source_key` on project,
//! customer, code and source key), so a replayed notification or receipt never credits twice.
//! Blocked customers, and sandbox purchases outside the project's sandbox testing access, credit
//! nothing. On D1 the ledger row and the balance are two writes, like `fr_db::ads::adjust_currency`'s
//! other callers.

use std::collections::HashSet;

use chrono::{DateTime, Utc};
use fr_core::entitlements::{ProductIdentity, product_keys_for};
use fr_core::events::webhook_store;
use fr_core::types::Store;
use serde_json::{Map, Value, json};

use fr_db::Executor;
use fr_db::models::{CustomerRow, QueryError};

/// `grantForPurchase`'s options.
pub(crate) struct Grant<'a> {
    pub project_id: &'a str,
    pub app_id: Option<&'a str>,
    pub customer: &'a CustomerRow,
    pub app_user_id: &'a str,
    pub store: Store,
    pub sandbox: bool,
    pub product_identifier: &'a str,
    pub product_plan_identifier: Option<&'a str>,
    pub trial: bool,
    pub transaction_id: &'a str,
    pub now: DateTime<Utc>,
}

/// One product grant of a currency (`product_grants[]`).
struct ProductGrant {
    product_ids: Vec<String>,
    amount: i64,
    trial_amount: i64,
}

fn grants_of(value: &Value) -> Vec<ProductGrant> {
    let number = |value: Option<&Value>| {
        value
            .and_then(|value| value.as_i64().or_else(|| value.as_f64().map(|v| v as i64)))
            .unwrap_or(0)
    };
    value
        .as_array()
        .map(|items| {
            items
                .iter()
                .map(|grant| ProductGrant {
                    product_ids: grant
                        .get("product_ids")
                        .and_then(Value::as_array)
                        .map(|ids| {
                            ids.iter()
                                .filter_map(|id| id.as_str().map(str::to_owned))
                                .collect()
                        })
                        .unwrap_or_default(),
                    amount: number(grant.get("amount")),
                    trial_amount: number(grant.get("trial_amount")),
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Credits the currencies whose product grants name this product. Returns the credited amounts per
/// currency code, in the currencies' order.
pub(crate) async fn grant_for_purchase(
    client: &fr_db::Client,
    grant: &Grant<'_>,
) -> Result<Vec<(String, i64)>, QueryError> {
    let currencies = client
        .query(
            "select code, name, description, product_grants from virtual_currencies \
             where project_id = $1 and state = 'active' order by created_at, code",
            &[&grant.project_id],
        )
        .await?;
    let currencies: Vec<(String, String, Option<String>, Vec<ProductGrant>)> = currencies
        .iter()
        .map(|row| {
            let grants: Option<Value> = row.get("product_grants");
            (
                row.get("code"),
                row.get("name"),
                row.get("description"),
                grants.as_ref().map(grants_of).unwrap_or_default(),
            )
        })
        .collect();
    if !currencies
        .iter()
        .any(|(_, _, _, grants)| !grants.is_empty())
    {
        return Ok(Vec::new());
    }
    // `accessOf`: blocked customers, and sandbox purchases outside the sandbox testing access.
    let access = fr_db::customers::project_access(client, grant.project_id).await?;
    let aliases = fr_db::models::aliases_of(client, &grant.customer.id).await?;
    let (blocked, sandbox_allowed) = access.access_for(&aliases);
    if blocked || (grant.sandbox && !sandbox_allowed) {
        return Ok(Vec::new());
    }
    let ids = product_keys_for(&ProductIdentity {
        store: grant.store.as_str(),
        product_identifier: grant.product_identifier,
        product_plan_identifier: grant.product_plan_identifier,
    });
    let products: Vec<(String, Option<String>, String)> = client
        .query(
            "select id, display_name, store_identifier, app_id from products where project_id = $1",
            &[&grant.project_id],
        )
        .await?
        .iter()
        .filter(|row| {
            let app_id: Option<String> = row.get("app_id");
            grant
                .app_id
                .is_none_or(|wanted| app_id.as_deref() == Some(wanted))
        })
        .map(|row| {
            (
                row.get::<_, String>("id"),
                row.get::<_, Option<String>>("display_name"),
                row.get::<_, String>("store_identifier"),
            )
        })
        .filter(|(_, _, store_identifier)| ids.contains(store_identifier))
        .collect();
    let product_ids: HashSet<&str> = products.iter().map(|(id, _, _)| id.as_str()).collect();
    // The name of the most specific catalog product the purchase matches (`product:plan` first).
    let product_name = ids.iter().find_map(|key| {
        products
            .iter()
            .find(|(_, _, store_identifier)| store_identifier == key)
            .and_then(|(_, name, _)| name.clone())
            .filter(|name| !name.is_empty())
    });
    let mut credited = Vec::new();
    for (code, name, description, grants) in &currencies {
        let amount: i64 = grants
            .iter()
            .filter(|product_grant| {
                product_grant
                    .product_ids
                    .iter()
                    .any(|id| product_ids.contains(id.as_str()))
            })
            .map(|product_grant| {
                if grant.trial {
                    product_grant.trial_amount
                } else {
                    product_grant.amount
                }
            })
            .sum();
        if amount <= 0 {
            continue;
        }
        let ledger_id = fr_db::purchases::new_id(client, "vct_", 16).await?;
        let Some(ledger_id) = fr_db::ads::adjust_currency(
            client,
            &ledger_id,
            grant.project_id,
            &grant.customer.id,
            code,
            amount,
            "purchase",
            Some(grant.transaction_id),
            None,
            grant.now,
        )
        .await?
        else {
            continue;
        };
        credited.push((code.clone(), amount));
        // RevenueCat sends this event for purchase grants only; API adjustments make no webhook.
        let fields = json!({
            "adjustments": [{
                "amount": amount,
                "currency": { "code": code, "description": description, "name": name },
            }],
            "product_display_name": product_name.clone().unwrap_or_else(|| grant.product_identifier.to_owned()),
            "product_id": grant.product_identifier,
            "purchase_environment": if grant.sandbox { "SANDBOX" } else { "PRODUCTION" },
            "source": "in_app_purchase",
            "store": webhook_store(grant.store),
            "transaction_id": grant.transaction_id,
            "virtual_currency_transaction_id": format!("vatx{}", ledger_id.chars().skip(4).collect::<String>()),
        });
        record_raw_event(
            client,
            grant,
            "VIRTUAL_CURRENCY_TRANSACTION",
            fields.as_object().cloned().unwrap_or_default(),
        )
        .await?;
    }
    Ok(credited)
}

/// `recordRawEvent` (default shape): the event's own fields, then `aliases`, `app_id`,
/// `app_user_id`, `event_timestamp_ms`, `subscriber_attributes`, `type` and `id`; the `events`
/// row and its deliveries.
async fn record_raw_event(
    client: &fr_db::Client,
    grant: &Grant<'_>,
    event_type: &str,
    fields: Map<String, Value>,
) -> Result<(), QueryError> {
    let mut subscriber_attributes = Map::new();
    for attribute in fr_db::models::attributes_for(client, &grant.customer.id).await? {
        subscriber_attributes.insert(
            attribute.key,
            json!({ "value": attribute.value, "updated_at_ms": attribute.updated_at_ms }),
        );
    }
    let id = fr_db::purchases::new_event_id(client).await?;
    let aliases = fr_db::models::aliases_of(client, &grant.customer.id).await?;
    let mut event = fields;
    event.insert("aliases".to_owned(), json!(aliases));
    event.insert("app_id".to_owned(), json!(grant.app_id));
    event.insert("app_user_id".to_owned(), json!(grant.app_user_id));
    event.insert(
        "event_timestamp_ms".to_owned(),
        json!(grant.now.timestamp_millis()),
    );
    event.insert(
        "subscriber_attributes".to_owned(),
        Value::Object(subscriber_attributes),
    );
    event.insert("type".to_owned(), json!(event_type));
    event.insert("id".to_owned(), json!(id));
    let environment = if grant.sandbox {
        "sandbox"
    } else {
        "production"
    };
    let created_at =
        fr_db::purchases::event_created_at(client, &grant.customer.id, grant.now).await?;
    fr_db::purchases::insert_event(
        client,
        &fr_db::purchases::EventValues {
            id: id.clone(),
            project_id: grant.project_id.to_owned(),
            customer_id: grant.customer.id.clone(),
            event_type: event_type.to_owned(),
            environment: environment.to_owned(),
            app_id: grant.app_id.map(str::to_owned),
            payload: json!({ "api_version": "1.0", "event": Value::Object(event.clone()) }),
            event_timestamp_ms: grant.now.timestamp_millis(),
            created_at,
        },
    )
    .await?;
    crate::event_queue::queue_deliveries(
        client,
        &crate::event_queue::RecordedEvent {
            project_id: grant.project_id,
            event_id: &id,
            event_type,
            environment,
            app_id: grant.app_id,
            now: grant.now,
            event: &event,
        },
    )
    .await
}
