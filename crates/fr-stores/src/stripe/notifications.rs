//! Stripe webhooks: parsing, dedupe keys, routing and the answers Stripe retries on.
//!
//! Ported from `apps/server/src/stores/stripe/notifications.ts`. The HTTP handler, the database and
//! the hosted-checkout completion stay in the adapter; this module decides what a body is, which
//! notification row it becomes, and what an event or a failure answers. Signature verification is
//! [`crate::stripe::signature`].
//!
//! Stripe retries anything but 2xx for three days, so the adapter answers 2xx once an event is
//! handled or can never be handled, and 5xx for temporary failures.

use chrono::{DateTime, Utc};
use fr_core::Environment;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::stripe::api::{StripeApiError, StripeErrorKind, StripeEvent};

/// The notification body a signed request that is not an event stores (as `stripe_{app}_invalid_{id}`).
pub const INVALID_NOTIFICATION_SUFFIX: &str = "invalid";
/// The longest raw body a notification row keeps.
pub const MAX_BODY: usize = 64_000;
/// The message of a 5xx answer: Stripe retries.
pub const STORE_PROBLEM_MESSAGE: &str = "Temporary failure; Stripe will retry.";
/// A connected app's own endpoint acknowledges Stripe's copies and drops them.
pub const CONNECTED_APP_MESSAGE: &str = "This app is connected with Stripe Connect; its events arrive at FullRevenue's Connect endpoint. You can remove this endpoint from your Stripe account.";
/// The message when no signing secret is saved.
pub const NO_SECRET_MESSAGE: &str =
    "Add the webhook signing secret (whsec_…) in the app's settings.";
/// The message of a body that parses but is not an event.
pub const NOT_AN_EVENT_MESSAGE: &str = "The body is not a Stripe event.";

/// `parseEvent`: a JSON object with a string `id` and a string `type`.
pub fn parse_event(raw: &str) -> Option<StripeEvent> {
    let value: Value = serde_json::from_str(raw).ok()?;
    if !value.is_object() {
        return None;
    }
    value.get("id")?.as_str()?;
    value.get("type")?.as_str()?;
    serde_json::from_value(value).ok()
}

/// What family an event belongs to, for routing and dashboards.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EventKind {
    Subscription,
    Invoice,
    CheckoutSession,
    Charge,
    AccountUpdated,
    AccountDeauthorized,
    Other,
}

/// `eventKind` of a Stripe event type. The adapter still routes with
/// [`crate::stripe::sync::route_event`]; this is the coarse family (a `charge.refunded` is a
/// `Charge`, an account event is Connect's).
pub fn event_kind(event_type: &str) -> EventKind {
    if crate::stripe::sync::is_subscription_event(event_type) {
        EventKind::Subscription
    } else if crate::stripe::sync::is_invoice_event(event_type) {
        EventKind::Invoice
    } else if event_type.starts_with("checkout.session.") {
        EventKind::CheckoutSession
    } else if event_type.starts_with("charge.") {
        EventKind::Charge
    } else if event_type == "account.updated" {
        EventKind::AccountUpdated
    } else if event_type == "account.application.deauthorized" {
        EventKind::AccountDeauthorized
    } else {
        EventKind::Other
    }
}

/// The event's object id (`event.data.object.id`), the notification's subtype.
pub fn object_id(event: &StripeEvent) -> Option<&str> {
    event.data.object.get("id").and_then(Value::as_str)
}

/// The event object's metadata, when it is an object (hosted checkouts and subscriptions carry
/// theirs).
pub fn object_metadata(event: &StripeEvent) -> Option<&Map<String, Value>> {
    event.data.object.get("metadata").and_then(Value::as_object)
}

/// A session from FullRevenue's hosted checkout completes its web checkout instead of going through
/// the store sync: `checkout.session.completed` or `async_payment_succeeded` with
/// `metadata.fr_checkout`.
pub fn hosted_checkout_session_id(event: &StripeEvent) -> Option<&str> {
    if event.event_type != "checkout.session.completed"
        && event.event_type != "checkout.session.async_payment_succeeded"
    {
        return None;
    }
    let session_id = object_id(event)?;
    object_metadata(event)?
        .get("fr_checkout")
        .and_then(Value::as_str)?;
    Some(session_id)
}

/// `stripe_{appId}_{eventId}`: one row per app and event, so a redelivery is a duplicate.
pub fn notification_id(app_id: &str, event_id: &str) -> String {
    format!("stripe_{app_id}_{event_id}")
}

/// The row of a signed body that is not an event: an id of its own, so it can never take a real
/// event's id. The adapter supplies the random part (a UUID in the TypeScript).
pub fn invalid_notification_id(app_id: &str, unique: &str) -> String {
    format!("stripe_{app_id}_{INVALID_NOTIFICATION_SUFFIX}_{unique}")
}

/// The `type`, `subtype` and environment a notification row records.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotificationRecord {
    pub id: String,
    pub event_type: String,
    pub subtype: Option<String>,
    pub environment: Environment,
}

/// The row one verified event inserts, before the adapter processes it.
pub fn notification_record(app_id: &str, event: &StripeEvent) -> NotificationRecord {
    NotificationRecord {
        id: notification_id(app_id, &event.id),
        event_type: event.event_type.clone(),
        subtype: object_id(event).map(str::to_owned),
        environment: event_environment(event),
    }
}

/// `environment`: a test-mode event is sandbox.
pub fn event_environment(event: &StripeEvent) -> Environment {
    if event.livemode == Some(false) {
        Environment::Sandbox
    } else {
        Environment::Production
    }
}

/// The environment a processed event records: a test-mode event or a sandbox purchase.
pub fn record_environment(event: &StripeEvent, sandbox_purchase: bool) -> Environment {
    if event.livemode == Some(false) || sandbox_purchase {
        Environment::Sandbox
    } else {
        Environment::Production
    }
}

/// `eventTime`: the event's `created`, or `now` when it has none.
pub fn event_time(event: &StripeEvent, now: DateTime<Utc>) -> DateTime<Utc> {
    event
        .created
        .and_then(|seconds| DateTime::from_timestamp(seconds, 0))
        .unwrap_or(now)
}

/// `stripe_webhook_secret`: the saved signing secret, trimmed, or `None`.
pub fn webhook_secret(credentials: &Value) -> Option<String> {
    credentials
        .get("stripe_webhook_secret")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|secret| !secret.is_empty())
        .map(str::to_owned)
}

/// `raw.slice(0, 64_000)`: what a notification row keeps of a body.
pub fn truncate_body(raw: &str) -> String {
    raw.chars().take(MAX_BODY).collect()
}

/// The headers a forwarded notification carries: Stripe's own signature, so the developer's backend
/// can verify the body exactly as Stripe sent it.
pub fn forward_headers(signature: Option<&str>) -> Vec<(String, String)> {
    match signature {
        Some(signature) => vec![("stripe-signature".to_owned(), signature.to_owned())],
        None => Vec::new(),
    }
}

/// The status a handler answers (`{"status": …}`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotificationStatus {
    Processed,
    Duplicate,
    Ignored,
    Invalid,
    UnknownPurchase,
    Disconnected,
    OtherMode,
    UnknownAccount,
}

impl NotificationStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Processed => "processed",
            Self::Duplicate => "duplicate",
            Self::Ignored => "ignored",
            Self::Invalid => "invalid",
            Self::UnknownPurchase => "unknown_purchase",
            Self::Disconnected => "disconnected",
            Self::OtherMode => "other_mode",
            Self::UnknownAccount => "unknown_account",
        }
    }
}

/// What an event answers: a 200 with a status, or a 500 that makes Stripe retry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotificationAnswer {
    /// 200 `{"status": …}`.
    Status(NotificationStatus),
    /// 500 `{code: 7101, message: "Temporary failure; Stripe will retry."}`.
    StoreProblem,
}

impl NotificationAnswer {
    pub fn http_status(&self) -> u16 {
        match self {
            Self::Status(_) => 200,
            Self::StoreProblem => 500,
        }
    }

    /// The JSON body the endpoint answers.
    pub fn body(&self) -> Value {
        match self {
            Self::Status(status) => serde_json::json!({ "status": status.as_str() }),
            Self::StoreProblem => serde_json::json!({
                "code": crate::stripe::api::RC_STORE_PROBLEM,
                "message": STORE_PROBLEM_MESSAGE,
            }),
        }
    }

    /// The provider's status string, when the answer is a 200.
    pub fn status(&self) -> Option<&'static str> {
        match self {
            Self::Status(status) => Some(status.as_str()),
            Self::StoreProblem => None,
        }
    }
}

/// A processed event (or a hosted checkout completion).
pub fn success(status: NotificationStatus) -> NotificationAnswer {
    NotificationAnswer::Status(status)
}

/// The answer of a redelivered event whose row is already processed.
pub fn duplicate() -> NotificationAnswer {
    NotificationAnswer::Status(NotificationStatus::Duplicate)
}

/// What to record and answer when processing an event failed. `processed_at` is set for `invalid`
/// (Stripe must stop retrying an event that can never succeed); credentials failures are surfaced to
/// the adapter's credential health, like `recordCredentialFailure`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    pub answer: NotificationAnswer,
    pub record_error: String,
    pub processed_at: bool,
    pub credential_failure: bool,
}

/// `processStripeEvent`'s catch branch for a Stripe error.
pub fn failure_for(error: &StripeApiError) -> Failure {
    match error.kind {
        StripeErrorKind::NotFound | StripeErrorKind::Invalid => Failure {
            answer: NotificationAnswer::Status(NotificationStatus::Invalid),
            record_error: format!("Stripe: {}", error.message),
            processed_at: true,
            credential_failure: false,
        },
        StripeErrorKind::Credentials => Failure {
            answer: NotificationAnswer::StoreProblem,
            record_error: error.message.clone(),
            processed_at: false,
            credential_failure: true,
        },
        StripeErrorKind::Transient => Failure {
            answer: NotificationAnswer::StoreProblem,
            record_error: error.message.clone(),
            processed_at: false,
            credential_failure: false,
        },
    }
}

/// A hosted checkout's answer: completed is `processed`, anything else (expired, already redeemed)
/// is `ignored`.
pub fn hosted_checkout_answer(completed: bool) -> NotificationAnswer {
    NotificationAnswer::Status(if completed {
        NotificationStatus::Processed
    } else {
        NotificationStatus::Ignored
    })
}
