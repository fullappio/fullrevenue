//! Paddle webhook events: which ones move a purchase, and which app user a new purchase belongs to.
//!
//! Ported from `apps/server/src/stores/paddle/sync.ts` (the pure half). The TypeScript's
//! `handlePaddleEvent` re-reads a subscription from Paddle and applies it; the reads and the
//! purchase pipeline live in `fr_api::paddle_notifications`, this module decides what to read.

use fr_core::js::truncate_utf16;
use serde_json::Value;

use super::api::{PaddleAdjustment, PaddleApiError};

/// The subscription events that move the chain (`subscription.resumed` and `imported` included).
pub const SUBSCRIPTION_EVENTS: &[&str] = &[
    "subscription.created",
    "subscription.activated",
    "subscription.trialing",
    "subscription.updated",
    "subscription.past_due",
    "subscription.paused",
    "subscription.resumed",
    "subscription.canceled",
    "subscription.imported",
];

/// The transaction events. A transaction that pays a period re-reads its subscription; a one-time
/// transaction is re-read as a whole.
pub const TRANSACTION_EVENTS: &[&str] = &[
    "transaction.completed",
    "transaction.paid",
    "transaction.past_due",
    "transaction.payment_failed",
    "transaction.billed",
    "transaction.updated",
];

/// The adjustment events (a full refund or a chargeback, and its reversal).
pub const ADJUSTMENT_EVENTS: &[&str] = &["adjustment.created", "adjustment.updated"];

/// What Apply in Paddle subscribes the destination to (`PADDLE_EVENTS`).
pub fn paddle_events() -> Vec<&'static str> {
    let mut events = Vec::new();
    events.extend_from_slice(SUBSCRIPTION_EVENTS);
    events.extend_from_slice(TRANSACTION_EVENTS);
    events.extend_from_slice(ADJUSTMENT_EVENTS);
    events
}

/// One Paddle notification body (`PaddleEvent`).
#[derive(Debug, Clone, PartialEq)]
pub struct PaddleEvent {
    pub event_id: String,
    pub event_type: String,
    pub occurred_at: Option<String>,
    /// Paddle's own notification id: a simulated event has none.
    pub notification_id: Option<String>,
    /// `data`: the object the event names.
    pub data: Value,
}

/// `JSON.parse` + the event shape check: an object with a string `event_id` and `event_type`.
pub fn parse_event(raw: &str) -> Option<PaddleEvent> {
    let value: Value = serde_json::from_str(raw).ok()?;
    let event_id = value.get("event_id")?.as_str()?.to_owned();
    let event_type = value.get("event_type")?.as_str()?.to_owned();
    Some(PaddleEvent {
        event_id,
        event_type,
        occurred_at: value
            .get("occurred_at")
            .and_then(Value::as_str)
            .map(str::to_owned),
        notification_id: value
            .get("notification_id")
            .and_then(Value::as_str)
            .map(str::to_owned),
        data: value.get("data").cloned().unwrap_or(Value::Null),
    })
}

/// `event.data.id`: the subscription's, transaction's or adjustment's id.
pub fn object_id(event: &PaddleEvent) -> Option<String> {
    event
        .data
        .get("id")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
        .map(str::to_owned)
}

/// Simulated events (Paddle's "Simulate" tool) prove the URL and the secret work but name no real
/// purchase; RevenueCat ignores them too.
pub fn is_simulated(event: &PaddleEvent) -> bool {
    event.event_id.starts_with("ntfsimevt_") || event.notification_id.is_none()
}

/// The string `data.custom_data` carries when it is an object.
pub fn custom_data(event: &PaddleEvent) -> Option<Value> {
    event
        .data
        .get("custom_data")
        .filter(|value| value.is_object())
        .cloned()
}

/// An adjustment the event names.
pub fn adjustment_of(event: &PaddleEvent) -> Result<PaddleAdjustment, PaddleApiError> {
    serde_json::from_value(event.data.clone())
        .map_err(|_| PaddleApiError::invalid("The Paddle adjustment is not valid."))
}

/// What one event asks the caller to do.
#[derive(Debug, Clone, PartialEq)]
pub enum EventRoute {
    /// Re-read the subscription and apply it (`syncSubscription`).
    Subscription {
        id: String,
        custom_data: Option<Value>,
    },
    /// Re-read the transaction (the one-time transaction as Paddle has it now).
    Transaction {
        id: String,
        custom_data: Option<Value>,
    },
    /// A refund or a chargeback for the transaction.
    Adjustment(PaddleAdjustment),
    /// Nothing this server records.
    Ignored,
}

/// `handlePaddleEvent`'s decision: subscriptions are re-read from Paddle, so delivery order does not
/// matter.
pub fn route_event(event: &PaddleEvent) -> EventRoute {
    let subscription_id = event
        .data
        .get("subscription_id")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty());
    if SUBSCRIPTION_EVENTS.contains(&event.event_type.as_str()) {
        return match object_id(event) {
            Some(id) => EventRoute::Subscription {
                id,
                custom_data: custom_data(event),
            },
            None => EventRoute::Ignored,
        };
    }
    if TRANSACTION_EVENTS.contains(&event.event_type.as_str()) {
        if let Some(id) = subscription_id {
            return EventRoute::Subscription {
                id: id.to_owned(),
                custom_data: custom_data(event),
            };
        }
        let Some(id) = object_id(event) else {
            return EventRoute::Ignored;
        };
        return EventRoute::Transaction {
            id,
            custom_data: custom_data(event),
        };
    }
    if ADJUSTMENT_EVENTS.contains(&event.event_type.as_str()) {
        return adjustment_of(event).map_or(EventRoute::Ignored, EventRoute::Adjustment);
    }
    EventRoute::Ignored
}

/// `trackNewPurchases`: an unknown purchase gets a new anonymous customer.
pub fn tracks_new_purchases(credentials: &Value) -> bool {
    credentials.get("track_new_purchases") == Some(&Value::Bool(true))
}

/// Which app user id a purchase first seen in a notification belongs to (only with "track new
/// purchases"): a key of the subscription's or transaction's `custom_data` (RevenueCat's "Metadata
/// field key", default `app_user_id`), else anonymous.
pub fn app_user_id_for(credentials: &Value, custom_data: Option<&Value>) -> Option<String> {
    if credentials
        .get("app_user_id_source")
        .and_then(Value::as_str)
        == Some("anonymous")
    {
        return None;
    }
    let key = credentials
        .get("app_user_id_custom_data_key")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|key| !key.is_empty())
        .unwrap_or("app_user_id");
    match custom_data.and_then(|data| data.get(key)) {
        Some(Value::String(value)) if !value.trim().is_empty() => {
            Some(truncate_utf16(value.trim(), 100))
        }
        Some(Value::Number(value)) => Some(value.to_string()),
        _ => None,
    }
}

/// What applying one event did (`SyncResult`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncStatus {
    Processed,
    UnknownPurchase,
    Ignored,
}

impl SyncStatus {
    /// The word in the `{"status": …}` answer.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Processed => "processed",
            Self::UnknownPurchase => "unknown_purchase",
            Self::Ignored => "ignored",
        }
    }
}

/// The outcome of one event, and whether its purchase is sandbox.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SyncResult {
    pub status: SyncStatus,
    pub sandbox: Option<bool>,
}

impl SyncResult {
    pub fn new(status: SyncStatus, sandbox: Option<bool>) -> Self {
        Self { status, sandbox }
    }

    pub fn ignored(sandbox: Option<bool>) -> Self {
        Self::new(SyncStatus::Ignored, sandbox)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn event(value: Value) -> PaddleEvent {
        parse_event(&value.to_string()).expect("a Paddle event")
    }

    #[test]
    fn an_event_needs_an_id_and_a_type() {
        assert!(parse_event("{}").is_none());
        assert!(parse_event(r#"{"event_id":"evt_1"}"#).is_none());
        assert!(parse_event("not json").is_none());
        let parsed = event(json!({
            "event_id": "evt_1", "event_type": "subscription.created",
            "occurred_at": "2026-09-01T00:00:00Z", "notification_id": "ntf_1",
            "data": {"id": "sub_1"}
        }));
        assert_eq!(parsed.event_id, "evt_1");
        assert_eq!(object_id(&parsed).as_deref(), Some("sub_1"));
        assert!(!is_simulated(&parsed));
    }

    #[test]
    fn a_simulated_event_names_no_notification() {
        let simulated =
            event(json!({"event_id": "ntfsimevt_1", "event_type": "subscription.created"}));
        assert!(is_simulated(&simulated));
        let real = event(json!({
            "event_id": "evt_1", "event_type": "x", "notification_id": "ntf_1", "data": {}
        }));
        assert!(!is_simulated(&real));
    }

    #[test]
    fn subscriptions_and_transactions_route_to_their_reads() {
        let created = event(json!({
            "event_id": "evt_1", "event_type": "subscription.created",
            "data": {"id": "sub_1", "custom_data": {"app_user_id": "user_1"}}
        }));
        assert_eq!(
            route_event(&created),
            EventRoute::Subscription {
                id: "sub_1".to_owned(),
                custom_data: Some(json!({"app_user_id": "user_1"}))
            }
        );

        let renewal = event(json!({
            "event_id": "evt_2", "event_type": "transaction.completed",
            "data": {"id": "txn_1", "subscription_id": "sub_1"}
        }));
        assert_eq!(
            route_event(&renewal),
            EventRoute::Subscription {
                id: "sub_1".to_owned(),
                custom_data: None
            }
        );

        let one_time = event(json!({
            "event_id": "evt_3", "event_type": "transaction.completed", "data": {"id": "txn_9"}
        }));
        assert_eq!(
            route_event(&one_time),
            EventRoute::Transaction {
                id: "txn_9".to_owned(),
                custom_data: None
            }
        );

        let ignored =
            event(json!({"event_id": "evt_4", "event_type": "product.created", "data": {}}));
        assert_eq!(route_event(&ignored), EventRoute::Ignored);
    }

    #[test]
    fn an_adjustment_parses_into_the_refund_shape() {
        let adjustment = event(json!({
            "event_id": "evt_5", "event_type": "adjustment.updated",
            "data": {"id": "adj_1", "action": "refund", "type": "full", "status": "approved",
                     "transaction_id": "txn_1", "subscription_id": null, "created_at": "2026-09-02T00:00:00Z"}
        }));
        let EventRoute::Adjustment(adjustment) = route_event(&adjustment) else {
            panic!("an adjustment");
        };
        assert_eq!(adjustment.id, "adj_1");
        assert_eq!(adjustment.action, "refund");
        assert_eq!(adjustment.adjustment_type.as_deref(), Some("full"));
        assert_eq!(adjustment.status, "approved");
    }

    #[test]
    fn the_app_user_id_follows_the_custom_data_key() {
        let credentials = json!({});
        assert_eq!(
            app_user_id_for(&credentials, Some(&json!({"app_user_id": "  user_1  "}))).as_deref(),
            Some("user_1")
        );
        assert_eq!(
            app_user_id_for(&credentials, Some(&json!({"app_user_id": 42}))).as_deref(),
            Some("42")
        );
        assert_eq!(app_user_id_for(&credentials, Some(&json!({}))), None);
        let keyed = json!({"app_user_id_custom_data_key": "uid"});
        assert_eq!(
            app_user_id_for(&keyed, Some(&json!({"uid": "abc", "app_user_id": "no"}))).as_deref(),
            Some("abc")
        );
        let anonymous = json!({"app_user_id_source": "anonymous"});
        assert_eq!(
            app_user_id_for(&anonymous, Some(&json!({"app_user_id": "user_1"}))),
            None
        );
        let long = "x".repeat(120);
        assert_eq!(
            app_user_id_for(&credentials, Some(&json!({"app_user_id": long}))).map(|id| id.len()),
            Some(100)
        );
    }

    #[test]
    fn tracking_is_off_unless_the_credential_says_true() {
        assert!(!tracks_new_purchases(&json!({})));
        assert!(tracks_new_purchases(&json!({"track_new_purchases": true})));
        assert!(!tracks_new_purchases(
            &json!({"track_new_purchases": "yes"})
        ));
    }
}
