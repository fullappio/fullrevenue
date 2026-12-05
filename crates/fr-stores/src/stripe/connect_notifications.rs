//! The platform's Connect webhook endpoint: `POST /v1/notifications/stripe-connect`.
//!
//! Ported from `apps/server/src/stores/stripe/connect-notifications.ts`. Stripe sends every
//! connected account's events here with `account` set, signed with the platform endpoint's secret.
//! Each event is handled for every app connected to that account, exactly as on the app's own
//! endpoint; deauthorization disconnects. The app lookup, the signature check and the state writes
//! stay in the adapter.

use fr_core::Environment;
use serde_json::Value;

use crate::stripe::api::StripeEvent;
use crate::stripe::notifications::{event_environment, notification_id, object_id};

/// The endpoint's answer when the server has no Connect webhook secrets.
pub const CONNECT_NOT_SET_UP: &str = "Stripe Connect is not set up on this server.";
/// The endpoint's answer when one app's processing failed temporarily.
pub const CONNECT_TEMPORARY_FAILURE: &str = "Temporary failure; Stripe will retry.";
/// The status of an event for an account no app is connected to.
pub const UNKNOWN_ACCOUNT: &str = "unknown_account";
/// The status of an event whose mode is not the connection's.
pub const OTHER_MODE: &str = "other_mode";
/// The status after a deauthorization.
pub const DISCONNECTED: &str = "disconnected";

/// The account an event belongs to, when it is a well-formed `acct_…` (`/^acct_[A-Za-z0-9]+$/`).
pub fn connect_account(event: &StripeEvent) -> Option<&str> {
    let account = event.account.as_deref()?;
    let rest = account.strip_prefix("acct_")?;
    if rest.is_empty() || !rest.bytes().all(|byte| byte.is_ascii_alphanumeric()) {
        return None;
    }
    Some(account)
}

/// Events on the platform's own account carry no `account`: nothing of a developer's.
pub fn is_platform_event(event: &StripeEvent) -> bool {
    connect_account(event).is_none()
}

/// Which key a connection acts with (`credentials.stripe_connect_mode`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectMode {
    Live,
    Test,
}

impl ConnectMode {
    /// `mode` of a connection: `test` or `live` (the default).
    pub fn of(credentials: &Value) -> Self {
        match credentials
            .get("stripe_connect_mode")
            .and_then(Value::as_str)
        {
            Some("test") => Self::Test,
            _ => Self::Live,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Live => "live",
            Self::Test => "test",
        }
    }
}

impl std::fmt::Display for ConnectMode {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// A test-mode connection acts with the platform's test key: live events are not its own (and the
/// other way round). An event that says nothing about its mode is accepted.
pub fn mode_accepts(livemode: Option<bool>, mode: ConnectMode) -> bool {
    match livemode {
        Some(livemode) => livemode == (mode == ConnectMode::Live),
        None => true,
    }
}

/// `account.updated` / `account.application.deauthorized`.
pub fn is_account_updated(event: &StripeEvent) -> bool {
    event.event_type == "account.updated"
}

pub fn is_deauthorized(event: &StripeEvent) -> bool {
    event.event_type == "account.application.deauthorized"
}

/// The application object of a deauthorization (`ca_…` names the platform, not the account).
pub fn deauthorization_application_id(event: &StripeEvent) -> Option<&str> {
    if !is_deauthorized(event) {
        return None;
    }
    object_id(event)
}

/// Another platform's deauthorization (impossible with our secret) is ignored: the application
/// object names the platform, and only ours disconnects.
pub fn is_foreign_deauthorization(event: &StripeEvent, client_id: Option<&str>) -> bool {
    let Some(client_id) = client_id else {
        return false;
    };
    match deauthorization_application_id(event) {
        Some(application) => application.starts_with("ca_") && application != client_id,
        None => false,
    }
}

/// What `account.updated` says about onboarding.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AccountStatus {
    pub charges_enabled: Option<bool>,
    pub details_submitted: Option<bool>,
    pub email: Option<String>,
}

/// The fields `accountUpdated` stores from the event object.
pub fn account_updated(object: &Value) -> AccountStatus {
    AccountStatus {
        charges_enabled: object.get("charges_enabled").and_then(Value::as_bool),
        details_submitted: object.get("details_submitted").and_then(Value::as_bool),
        email: object
            .get("email")
            .and_then(Value::as_str)
            .map(str::to_owned),
    }
}

/// The endpoint's status when several apps are connected: one status, or theirs joined by commas.
pub fn joined_status(statuses: &[&str]) -> String {
    statuses.join(",")
}

/// The environment a Connect event records.
pub fn record_environment(event: &StripeEvent) -> Environment {
    event_environment(event)
}

/// The notification row id of a Connect event for one app (the same key as the app's own endpoint,
/// so a copy sent to both places is one row).
pub fn connect_notification_id(app_id: &str, event_id: &str) -> String {
    notification_id(app_id, event_id)
}

/// The Connect endpoint's answer. Its status is free text: one app's status, or several joined by
/// commas.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConnectAnswer {
    /// 200 `{"status": "…"}`.
    Status(String),
    /// 500 `{code: 7101, message: "Temporary failure; Stripe will retry."}`.
    StoreProblem,
}

impl ConnectAnswer {
    pub fn http_status(&self) -> u16 {
        match self {
            Self::Status(_) => 200,
            Self::StoreProblem => 500,
        }
    }

    pub fn body(&self) -> Value {
        match self {
            Self::Status(status) => serde_json::json!({ "status": status }),
            Self::StoreProblem => serde_json::json!({
                "code": crate::stripe::api::RC_STORE_PROBLEM,
                "message": CONNECT_TEMPORARY_FAILURE,
            }),
        }
    }

    pub fn status(&self) -> Option<&str> {
        match self {
            Self::Status(status) => Some(status),
            Self::StoreProblem => None,
        }
    }
}

/// The answer of a target loop: any 5xx makes Stripe retry; otherwise the joined statuses.
pub fn targets_answer(statuses: &[&str], failed: bool) -> ConnectAnswer {
    if failed {
        ConnectAnswer::StoreProblem
    } else {
        ConnectAnswer::Status(joined_status(statuses))
    }
}

/// A platform event (no `account`) is acknowledged and dropped.
pub fn platform_answer() -> ConnectAnswer {
    ConnectAnswer::Status("ignored".to_owned())
}

/// An event for an account no app is connected to.
pub fn unknown_account_answer() -> ConnectAnswer {
    ConnectAnswer::Status(UNKNOWN_ACCOUNT.to_owned())
}

/// After a deauthorization.
pub fn disconnected_answer() -> ConnectAnswer {
    ConnectAnswer::Status(DISCONNECTED.to_owned())
}
