//! App Store Server Notifications V2: the decoded payload, its type and subtype, and the decisions
//! the notification handler takes from it.
//!
//! Ported from `apps/server/src/stores/apple/notifications.ts`, with the database and the HTTP route
//! removed. The handler in `apps/server` did five things this module keeps pure:
//!
//! 1. read `{ signedPayload }` and verify Apple's signature ([`verify_notification_body`], using
//!    [`crate::apple::verify_apple_jws`]);
//! 2. check the payload names this app's bundle id and Apple app id ([`check_app`]);
//! 3. decide what the notification is ([`action_of`]): a test, a summary, a consumption request, a
//!    refund decision, a state change to apply, or something to observe;
//! 4. translate the notification type and subtype into renewal-info overrides ([`overrides`]) when
//!    Apple's signed renewal info is missing or lags;
//! 5. turn a verified transaction into the purchase to store ([`plan_application`]), refusing to
//!    roll a chain back to an older period.
//!
//! Event types (`INITIAL_PURCHASE`, `RENEWAL`, `CANCELLATION`, `BILLING_ISSUE`, `PRODUCT_CHANGE`,
//! `SUBSCRIPTION_EXTENDED`, `REFUND_REVERSED`, `PRICE_INCREASE_CONSENT_*`, …) are not invented here:
//! `fr-core`'s `diff_subscription` derives them from the stored and the new state, exactly as the
//! TypeScript server does through `applyFromStore`.

use chrono::{DateTime, Utc};
use fr_core::{PriceIncreaseStatus, Store, SubscriptionCancelReason};
use serde::{Deserialize, Serialize};

use crate::apple::jws::{AppleJwsError, AppleJwsOptions, verify_apple_jws};
use crate::apple::map::{
    AppleRenewalInfo, AppleTransaction, MapError, MapOptions, MapOverrides, PreviousDetection,
    VerifiedPurchase, VerifiedSubscription, date_ms, from_transaction,
};

/// Every `notificationType` App Store Server Notifications V2 defines.
pub const NOTIFICATION_TYPES: &[&str] = &[
    "CONSUMPTION_REQUEST",
    "DID_CHANGE_RENEWAL_PREF",
    "DID_CHANGE_RENEWAL_STATUS",
    "DID_FAIL_TO_RENEW",
    "DID_RENEW",
    "EXPIRED",
    "EXTERNAL_PURCHASE_TOKEN",
    "GRACE_PERIOD_EXPIRED",
    "OFFER_REDEEMED",
    "ONE_TIME_CHARGE",
    "PRICE_INCREASE",
    "REFUND",
    "REFUND_DECLINED",
    "REFUND_REVERSED",
    "RENEWAL_EXTENDED",
    "RENEWAL_EXTENSION",
    "REVOKE",
    "SUBSCRIBED",
    "TEST",
];

/// Every `subtype` App Store Server Notifications V2 defines.
pub const NOTIFICATION_SUBTYPES: &[&str] = &[
    "ACCEPTED",
    "AUTO_RENEW_DISABLED",
    "AUTO_RENEW_ENABLED",
    "BILLING_RECOVERY",
    "BILLING_RETRY",
    "DOWNGRADE",
    "FAILURE",
    "GRACE_PERIOD",
    "INITIAL_BUY",
    "PENDING",
    "PRICE_INCREASE",
    "PRODUCT_NOT_FOR_SALE",
    "RESUBSCRIBE",
    "SUMMARY",
    "UPGRADE",
    "VOLUNTARY",
];

/// Notification types whose signed transaction and renewal info describe a new state for the
/// purchase. Any other type only observes whether the purchase is known (insertion order matches the
/// TypeScript `Set`).
pub const STATE_CHANGES: &[&str] = &[
    "SUBSCRIBED",
    "DID_RENEW",
    "DID_FAIL_TO_RENEW",
    "GRACE_PERIOD_EXPIRED",
    "DID_CHANGE_RENEWAL_STATUS",
    "DID_CHANGE_RENEWAL_PREF",
    "EXPIRED",
    "REFUND",
    "REFUND_REVERSED",
    "REVOKE",
    "RENEWAL_EXTENDED",
    "OFFER_REDEEMED",
    "ONE_TIME_CHARGE",
    "PRICE_INCREASE",
];

/// `ResponseBodyV2DecodedPayload` (the fields this server reads).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct NotificationPayload {
    pub notification_type: Option<String>,
    pub subtype: Option<String>,
    /// Apple spells this `notificationUUID`, which `camelCase` would write `notificationUuid`.
    #[serde(rename = "notificationUUID")]
    pub notification_uuid: Option<String>,
    /// Epoch milliseconds; Apple signs the notification when it sends it.
    pub signed_date: Option<i64>,
    pub data: Option<NotificationData>,
    /// Present on the `SUMMARY` form of a mass notification (`RENEWAL_EXTENSION`).
    pub summary: Option<NotificationSummary>,
}

impl NotificationPayload {
    /// `notificationType`, when the signed payload has one.
    pub fn notification_type(&self) -> Option<&str> {
        self.notification_type
            .as_deref()
            .filter(|value| !value.is_empty())
    }

    /// `subtype`, when the signed payload has one.
    pub fn subtype(&self) -> Option<&str> {
        self.subtype.as_deref().filter(|value| !value.is_empty())
    }

    /// The bundle id the notification names: `data.bundleId`, else `summary.bundleId`.
    pub fn bundle_id(&self) -> Option<&str> {
        self.data
            .as_ref()
            .and_then(|data| data.bundle_id.as_deref())
            .filter(|value| !value.is_empty())
            .or_else(|| {
                self.summary
                    .as_ref()
                    .and_then(|summary| summary.bundle_id.as_deref())
                    .filter(|value| !value.is_empty())
            })
    }

    /// `data.environment`, else `summary.environment`, lower-cased like the stored row's
    /// `environment` (`Production` → `production`).
    pub fn environment(&self) -> Option<String> {
        self.data
            .as_ref()
            .and_then(|data| data.environment.as_deref())
            .filter(|value| !value.is_empty())
            .or_else(|| {
                self.summary
                    .as_ref()
                    .and_then(|summary| summary.environment.as_deref())
                    .filter(|value| !value.is_empty())
            })
            .map(str::to_ascii_lowercase)
    }

    /// The signed transaction, when the notification carries one.
    pub fn signed_transaction_info(&self) -> Option<&str> {
        self.data
            .as_ref()
            .and_then(|data| data.signed_transaction_info.as_deref())
            .filter(|value| !value.is_empty())
    }

    /// The signed renewal info, when the notification carries one.
    pub fn signed_renewal_info(&self) -> Option<&str> {
        self.data
            .as_ref()
            .and_then(|data| data.signed_renewal_info.as_deref())
            .filter(|value| !value.is_empty())
    }

    /// Why Apple asks for consumption information (`CONSUMPTION_REQUEST`), when it says.
    pub fn consumption_request_reason(&self) -> Option<&str> {
        self.data
            .as_ref()
            .and_then(|data| data.consumption_request_reason.as_deref())
            .filter(|value| !value.is_empty())
    }
}

/// `data` of a decoded notification.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct NotificationData {
    pub app_apple_id: Option<i64>,
    pub bundle_id: Option<String>,
    pub environment: Option<String>,
    pub signed_transaction_info: Option<String>,
    pub signed_renewal_info: Option<String>,
    /// `status` of the subscription group from the App Store Server API.
    pub status: Option<i64>,
    /// Apple's reason for a consumption request.
    pub consumption_request_reason: Option<String>,
}

/// `summary` of a decoded notification.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct NotificationSummary {
    pub bundle_id: Option<String>,
    pub environment: Option<String>,
}

/// The `{ signedPayload }` body Apple posts.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct NotificationBody {
    pub signed_payload: Option<String>,
}

/// The payload is not a notification Apple signed for this app or cannot be applied.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum NotificationError {
    #[error("The body is not JSON.")]
    NotJson,
    #[error("signedPayload is missing.")]
    MissingSignedPayload,
    #[error("The signed payload is not an App Store notification.")]
    NotANotification,
    #[error("The notification names no bundle id.")]
    MissingBundleId,
    #[error("The notification is for bundle id {found}, not {expected}.")]
    WrongBundle { found: String, expected: String },
    #[error("The notification is for Apple app id {found}, not {expected}.")]
    WrongAppAppleId { found: i64, expected: i64 },
}

/// Why [`verify_notification_body`] failed: an unsigned request (400) or a JWS that does not verify.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum NotificationVerifyError {
    #[error(transparent)]
    Body(#[from] NotificationError),
    #[error("The signed payload is not valid: {0}.")]
    Jws(#[from] AppleJwsError),
}

/// Reads `{ signedPayload }` from the raw request body.
pub fn decode_signed_payload(raw: &str) -> Result<String, NotificationError> {
    // Parse as JSON first, then read the field like `body?.signedPayload`: a valid JSON value
    // without a string payload is "signedPayload is missing", not "not JSON".
    let body: serde_json::Value =
        serde_json::from_str(raw).map_err(|_| NotificationError::NotJson)?;
    body.get("signedPayload")
        .and_then(serde_json::Value::as_str)
        .filter(|payload| !payload.is_empty())
        .map(str::to_owned)
        .ok_or(NotificationError::MissingSignedPayload)
}

/// Verifies Apple's signature over the notification and returns the decoded payload.
///
/// Every failure means Apple did not send this to this app (no JSON, no `signedPayload`, or a JWS
/// that does not verify), except a JWS error which is reported as such for logging.
pub fn verify_notification_body(
    raw: &str,
    options: &AppleJwsOptions,
) -> Result<NotificationPayload, NotificationVerifyError> {
    let signed = decode_signed_payload(raw)?;
    Ok(verify_apple_jws::<NotificationPayload>(&signed, options)?)
}

/// Checks a verified payload is a notification for this app.
///
/// `expected_bundle_id` is the app's `credentials.bundle_id`, else its bundle id (`None` skips the
/// check, like an app without one); `app_apple_id` is `credentials.app_apple_id` and is only checked
/// for production traffic, where Apple names it.
pub fn check_app(
    notification: &NotificationPayload,
    expected_bundle_id: Option<&str>,
    app_apple_id: Option<i64>,
) -> Result<(), NotificationError> {
    if notification.notification_type().is_none() {
        return Err(NotificationError::NotANotification);
    }
    let bundle_id = notification
        .bundle_id()
        .ok_or(NotificationError::MissingBundleId)?;
    if let Some(expected) = expected_bundle_id.filter(|expected| !expected.is_empty())
        && bundle_id != expected
    {
        return Err(NotificationError::WrongBundle {
            found: bundle_id.to_owned(),
            expected: expected.to_owned(),
        });
    }
    let production = notification
        .data
        .as_ref()
        .is_some_and(|data| data.environment.as_deref() == Some("Production"));
    if let (Some(expected), Some(found)) = (
        app_apple_id,
        notification
            .data
            .as_ref()
            .and_then(|data| data.app_apple_id),
    ) && production
        && found != expected
    {
        return Err(NotificationError::WrongAppAppleId { found, expected });
    }
    Ok(())
}

/// What the notification handler has to do, before any database read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotificationAction {
    /// `TEST` or a summary notification: acknowledge, nothing to store or apply.
    Acknowledge,
    /// No signed transaction: acknowledge, and report the purchase as unknown.
    NoPurchase,
    /// `CONSUMPTION_REQUEST`: answer Apple within its 12-hour window (Refund Control).
    ConsumptionRequest {
        /// `data.consumptionRequestReason`.
        reason: Option<String>,
        /// `signedDate`, the moment Apple sent the request.
        requested_at_ms: Option<i64>,
    },
    /// `REFUND_DECLINED`: record Apple's answer.
    RefundDeclined,
    /// A state change: verify the signed transaction and plan its application.
    StateChange,
    /// Anything else (`EXTERNAL_PURCHASE_TOKEN`, an unknown future type): acknowledge, and report
    /// whether the purchase is known.
    Observe,
}

/// `actionOf` in the TypeScript `processNotification`.
pub fn action_of(notification: &NotificationPayload) -> NotificationAction {
    if notification.notification_type() == Some("TEST") || notification.summary.is_some() {
        return NotificationAction::Acknowledge;
    }
    if notification.signed_transaction_info().is_none() {
        return NotificationAction::NoPurchase;
    }
    match notification.notification_type() {
        Some("CONSUMPTION_REQUEST") => NotificationAction::ConsumptionRequest {
            reason: notification.consumption_request_reason().map(str::to_owned),
            requested_at_ms: notification.signed_date,
        },
        Some("REFUND_DECLINED") => NotificationAction::RefundDeclined,
        Some(kind) if is_state_change(kind) => NotificationAction::StateChange,
        _ => NotificationAction::Observe,
    }
}

/// Whether the notification type describes a new state for the purchase.
pub fn is_state_change(notification_type: &str) -> bool {
    STATE_CHANGES.contains(&notification_type)
}

/// What the notification type itself tells us, for when the renewal info is missing or lags.
pub fn overrides(notification_type: &str, subtype: Option<&str>) -> MapOverrides {
    let mut overrides = MapOverrides::default();
    match notification_type {
        "DID_FAIL_TO_RENEW" | "GRACE_PERIOD_EXPIRED" => overrides.billing_issue = Some(true),
        "DID_RENEW" => overrides.billing_issue = Some(false),
        "DID_CHANGE_RENEWAL_STATUS" => match subtype {
            Some("AUTO_RENEW_DISABLED") => overrides.auto_renew = Some(false),
            Some("AUTO_RENEW_ENABLED") => overrides.auto_renew = Some(true),
            _ => {}
        },
        "EXPIRED" => match subtype {
            Some("BILLING_RETRY") => overrides.billing_issue = Some(true),
            Some("VOLUNTARY") => {
                overrides.auto_renew = Some(false);
                overrides.billing_issue = Some(false);
            }
            Some("PRICE_INCREASE") => {
                overrides.auto_renew = Some(false);
                overrides.billing_issue = Some(false);
                overrides.cancel_reason = Some(SubscriptionCancelReason::PriceIncrease);
            }
            _ => {}
        },
        "PRICE_INCREASE" => match subtype {
            Some("PENDING") => overrides.price_increase = Some(PriceIncreaseStatus::Pending),
            Some("ACCEPTED") => overrides.price_increase = Some(PriceIncreaseStatus::Accepted),
            _ => {}
        },
        _ => {}
    }
    overrides
}

/// When the notification was signed, or the caller's clock when it does not say.
pub fn detected_at(notification: &NotificationPayload, now: DateTime<Utc>) -> DateTime<Utc> {
    notification
        .signed_date
        .filter(|millis| *millis != 0)
        .and_then(DateTime::from_timestamp_millis)
        .unwrap_or(now)
}

/// When Apple's refund went through: the transaction's `revocationDate`, else now.
pub fn refund_at(
    transaction: &AppleTransaction,
    now: DateTime<Utc>,
) -> Result<DateTime<Utc>, MapError> {
    match transaction.revocation_date {
        Some(millis) => date_ms(millis),
        None => Ok(now),
    }
}

/// What is stored for a subscription chain, as far as a notification needs it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StoredChain {
    /// The stored period's start (`purchaseDate`), in epoch milliseconds.
    pub purchase_date_ms: i64,
    pub store_transaction_id: Option<String>,
    pub unsubscribe_detected_at: Option<DateTime<Utc>>,
    pub billing_issues_detected_at: Option<DateTime<Utc>>,
}

impl StoredChain {
    /// The stored row, for an adapter that already mapped it.
    pub fn from_subscription(subscription: &VerifiedSubscription) -> Self {
        Self {
            purchase_date_ms: subscription.purchase_date.timestamp_millis(),
            store_transaction_id: Some(subscription.store_transaction_id.clone()),
            unsubscribe_detected_at: subscription.unsubscribe_detected_at,
            billing_issues_detected_at: subscription.billing_issues_detected_at,
        }
    }

    /// The stored row from `fr-core`, for an adapter holding the database shape.
    pub fn from_core(subscription: &fr_core::Subscription) -> Self {
        Self {
            purchase_date_ms: subscription.purchase_date.timestamp_millis(),
            store_transaction_id: subscription.store_transaction_id.clone(),
            unsubscribe_detected_at: subscription.unsubscribe_detected_at,
            billing_issues_detected_at: subscription.billing_issues_detected_at,
        }
    }

    fn detection(&self) -> PreviousDetection {
        PreviousDetection {
            unsubscribe_detected_at: self.unsubscribe_detected_at,
            billing_issues_detected_at: self.billing_issues_detected_at,
        }
    }
}

/// The purchase to apply, and the follow-ups the adapter performs.
#[derive(Debug, Clone, PartialEq)]
pub struct ApplyPlan {
    pub purchase: VerifiedPurchase,
    /// Whether an unknown purchase becomes a new anonymous customer
    /// (`credentials.track_new_purchases`).
    pub create_if_unknown: bool,
    /// `appAccountToken`, when the SDK named the customer.
    pub app_user_id_hint: Option<String>,
    /// A `REFUND` notification: the adapter records the refund request's outcome even when the
    /// purchase itself is not applied.
    pub record_refund: bool,
}

/// What [`plan_application`] decided.
#[derive(Debug, Clone, PartialEq)]
pub enum ApplyDecision {
    /// An older period (a refund of a past renewal, a late notification): the chain never rolls back.
    /// A `REFUND` still records its outcome.
    OlderPeriod { record_refund: bool },
    /// Apply this verified purchase.
    Apply(Box<ApplyPlan>),
}

/// Maps the transaction of a state-change notification and decides whether it applies.
///
/// `previous` is the stored subscription for this chain, when one exists. The transaction must have
/// been verified and normalized by the adapter (`AppleTransaction::normalized`).
pub fn plan_application(
    notification: &NotificationPayload,
    transaction: &AppleTransaction,
    renewal: Option<&AppleRenewalInfo>,
    store: Store,
    now: DateTime<Utc>,
    previous: Option<&StoredChain>,
    create_if_unknown: bool,
) -> Result<ApplyDecision, MapError> {
    let notification_type = notification.notification_type().unwrap_or_default();
    let record_refund = notification_type == "REFUND";
    // An older period never rolls the chain back; RevenueCat reports only the latest period.
    if let Some(previous) = previous
        && previous.purchase_date_ms > transaction.purchase_date_ms()
        && previous.store_transaction_id.as_deref() != Some(transaction.transaction_id())
    {
        return Ok(ApplyDecision::OlderPeriod { record_refund });
    }
    let options = MapOptions {
        store,
        renewal,
        detected_at: detected_at(notification, now),
        previous: previous.map(StoredChain::detection),
        overrides: overrides(notification_type, notification.subtype()),
    };
    let purchase = from_transaction(transaction, &options)?;
    Ok(ApplyDecision::Apply(Box::new(ApplyPlan {
        purchase,
        create_if_unknown,
        app_user_id_hint: transaction.app_account_token.clone(),
        record_refund,
    })))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::apple::map::date_ms;
    use fr_core::{EventType, PeriodType, diff_subscription};
    use serde_json::{Value, json};

    const T0: i64 = 1_788_264_000_000;
    const DAY: i64 = 86_400_000;
    const BUNDLE: &str = "com.example.scanner";

    fn notification(
        kind: &str,
        subtype: Option<&str>,
        signed_date: Option<i64>,
    ) -> NotificationPayload {
        serde_json::from_value(json!({
            "notificationType": kind,
            "subtype": subtype,
            "notificationUUID": "6c4f6a9e-0000-4000-8000-000000000000",
            "version": "2.0",
            "signedDate": signed_date,
            "data": {
                "appAppleId": 1_234_567_890i64,
                "bundleId": BUNDLE,
                "environment": "Production",
            },
        }))
        .expect("a notification")
    }

    fn transaction(over: Value) -> AppleTransaction {
        let mut base = json!({
            "transactionId": "2000000001",
            "originalTransactionId": "2000000001",
            "bundleId": BUNDLE,
            "productId": "pro_monthly",
            "purchaseDate": T0,
            "originalPurchaseDate": T0,
            "expiresDate": T0 + 30 * DAY,
            "type": "Auto-Renewable Subscription",
            "inAppOwnershipType": "PURCHASED",
            "environment": "Production",
            "storefront": "USA",
            "price": 9990,
            "currency": "USD",
            "signedDate": T0,
        });
        let object = base.as_object_mut().expect("object");
        for (key, value) in over.as_object().expect("overrides") {
            if value.is_null() {
                object.remove(key);
            } else {
                object.insert(key.clone(), value.clone());
            }
        }
        serde_json::from_value::<AppleTransaction>(base)
            .expect("a transaction")
            .normalized()
            .expect("a normalized transaction")
    }

    fn renewal_info(over: Value) -> AppleRenewalInfo {
        let mut base = json!({
            "originalTransactionId": "2000000001",
            "productId": "pro_monthly",
            "autoRenewProductId": "pro_monthly",
            "autoRenewStatus": 1,
            "signedDate": T0,
        });
        let object = base.as_object_mut().expect("object");
        for (key, value) in over.as_object().expect("overrides") {
            if value.is_null() {
                object.remove(key);
            } else {
                object.insert(key.clone(), value.clone());
            }
        }
        serde_json::from_value(base).expect("renewal info")
    }

    fn subscription(purchase: &VerifiedPurchase) -> &VerifiedSubscription {
        match purchase {
            VerifiedPurchase::Subscription(subscription) => subscription,
            VerifiedPurchase::NonSubscription(_) => panic!("a subscription"),
        }
    }

    /// Applies a plan and returns the lifecycle events the change produces, like `applyFromStore`.
    fn apply(
        previous: Option<&VerifiedSubscription>,
        plan: &ApplyDecision,
        now_ms: i64,
    ) -> (VerifiedSubscription, Vec<EventType>) {
        let ApplyDecision::Apply(plan) = plan else {
            panic!("the plan must apply, not ignore");
        };
        let next = subscription(&plan.purchase).clone();
        let events = diff_subscription(
            previous.map(VerifiedSubscription::to_subscription).as_ref(),
            &next.to_subscription(),
            date_ms(now_ms).unwrap(),
        );
        (
            next,
            events.into_iter().map(|event| event.event_type).collect(),
        )
    }

    #[test]
    fn actions_follow_the_notification_type() {
        assert_eq!(
            action_of(&notification("TEST", None, Some(T0))),
            NotificationAction::Acknowledge
        );
        let mut summary = notification("RENEWAL_EXTENSION", Some("SUMMARY"), Some(T0));
        summary.summary = Some(NotificationSummary {
            bundle_id: Some(BUNDLE.into()),
            environment: Some("Production".into()),
        });
        assert_eq!(action_of(&summary), NotificationAction::Acknowledge);

        let mut no_purchase = notification("DID_RENEW", None, Some(T0));
        no_purchase.data.as_mut().unwrap().signed_transaction_info = None;
        assert_eq!(action_of(&no_purchase), NotificationAction::NoPurchase);

        let mut consumption = notification("CONSUMPTION_REQUEST", None, Some(T0));
        consumption.data.as_mut().unwrap().signed_transaction_info = Some("a.b.c".into());
        consumption
            .data
            .as_mut()
            .unwrap()
            .consumption_request_reason = Some("UNSATISFIED_WITH_PURCHASE".into());
        assert_eq!(
            action_of(&consumption),
            NotificationAction::ConsumptionRequest {
                reason: Some("UNSATISFIED_WITH_PURCHASE".into()),
                requested_at_ms: Some(T0),
            }
        );
        let mut declined = notification("REFUND_DECLINED", None, Some(T0));
        declined.data.as_mut().unwrap().signed_transaction_info = Some("a.b.c".into());
        assert_eq!(action_of(&declined), NotificationAction::RefundDeclined);

        let mut renewed = notification("DID_RENEW", None, Some(T0));
        renewed.data.as_mut().unwrap().signed_transaction_info = Some("a.b.c".into());
        assert_eq!(action_of(&renewed), NotificationAction::StateChange);

        let mut other = notification("EXTERNAL_PURCHASE_TOKEN", None, Some(T0));
        other.data.as_mut().unwrap().signed_transaction_info = Some("a.b.c".into());
        assert_eq!(action_of(&other), NotificationAction::Observe);
    }

    #[test]
    fn every_state_change_type_is_known() {
        for kind in STATE_CHANGES {
            assert!(NOTIFICATION_TYPES.contains(kind), "{kind}");
            assert!(is_state_change(kind));
        }
        for kind in [
            "TEST",
            "CONSUMPTION_REQUEST",
            "REFUND_DECLINED",
            "EXTERNAL_PURCHASE_TOKEN",
            "RENEWAL_EXTENSION",
        ] {
            assert!(!is_state_change(kind), "{kind}");
        }
    }

    #[test]
    fn overrides_follow_the_notification_type_and_subtype() {
        assert_eq!(
            overrides("DID_FAIL_TO_RENEW", None),
            MapOverrides {
                billing_issue: Some(true),
                ..MapOverrides::default()
            }
        );
        assert_eq!(
            overrides("GRACE_PERIOD_EXPIRED", None),
            MapOverrides {
                billing_issue: Some(true),
                ..MapOverrides::default()
            }
        );
        assert_eq!(
            overrides("DID_RENEW", Some("BILLING_RECOVERY")),
            MapOverrides {
                billing_issue: Some(false),
                ..MapOverrides::default()
            }
        );
        assert_eq!(
            overrides("DID_CHANGE_RENEWAL_STATUS", Some("AUTO_RENEW_DISABLED")),
            MapOverrides {
                auto_renew: Some(false),
                ..MapOverrides::default()
            }
        );
        assert_eq!(
            overrides("DID_CHANGE_RENEWAL_STATUS", Some("AUTO_RENEW_ENABLED")),
            MapOverrides {
                auto_renew: Some(true),
                ..MapOverrides::default()
            }
        );
        assert_eq!(
            overrides("EXPIRED", Some("BILLING_RETRY")),
            MapOverrides {
                billing_issue: Some(true),
                ..MapOverrides::default()
            }
        );
        assert_eq!(
            overrides("EXPIRED", Some("VOLUNTARY")),
            MapOverrides {
                auto_renew: Some(false),
                billing_issue: Some(false),
                ..MapOverrides::default()
            }
        );
        assert_eq!(
            overrides("EXPIRED", Some("PRICE_INCREASE")),
            MapOverrides {
                auto_renew: Some(false),
                billing_issue: Some(false),
                cancel_reason: Some(SubscriptionCancelReason::PriceIncrease),
                ..MapOverrides::default()
            }
        );
        assert_eq!(
            overrides("PRICE_INCREASE", Some("PENDING")),
            MapOverrides {
                price_increase: Some(PriceIncreaseStatus::Pending),
                ..MapOverrides::default()
            }
        );
        assert_eq!(
            overrides("PRICE_INCREASE", Some("ACCEPTED")),
            MapOverrides {
                price_increase: Some(PriceIncreaseStatus::Accepted),
                ..MapOverrides::default()
            }
        );
        assert_eq!(
            overrides("SUBSCRIBED", Some("INITIAL_BUY")),
            MapOverrides::default()
        );
        assert_eq!(overrides("PRICE_INCREASE", None), MapOverrides::default());
    }

    #[test]
    fn check_app_rejects_another_app() {
        let mut n = notification("DID_RENEW", None, Some(T0));
        n.data.as_mut().unwrap().signed_transaction_info = Some("a.b.c".into());
        assert_eq!(check_app(&n, Some(BUNDLE), Some(1_234_567_890)), Ok(()));
        assert_eq!(check_app(&n, None, None), Ok(()));

        let mut no_type = n.clone();
        no_type.notification_type = None;
        assert_eq!(
            check_app(&no_type, Some(BUNDLE), None),
            Err(NotificationError::NotANotification)
        );

        let mut no_bundle = n.clone();
        no_bundle.data.as_mut().unwrap().bundle_id = None;
        assert_eq!(
            check_app(&no_bundle, Some(BUNDLE), None),
            Err(NotificationError::MissingBundleId)
        );

        let mut wrong_bundle = n.clone();
        wrong_bundle.data.as_mut().unwrap().bundle_id = Some("com.evil.app".into());
        assert_eq!(
            check_app(&wrong_bundle, Some(BUNDLE), None),
            Err(NotificationError::WrongBundle {
                found: "com.evil.app".into(),
                expected: BUNDLE.into(),
            })
        );

        let mut wrong_app = n.clone();
        wrong_app.data.as_mut().unwrap().app_apple_id = Some(99);
        assert_eq!(
            check_app(&wrong_app, Some(BUNDLE), Some(1_234_567_890)),
            Err(NotificationError::WrongAppAppleId {
                found: 99,
                expected: 1_234_567_890,
            })
        );
        // Sandbox traffic is not checked against the production Apple app id.
        let mut sandbox = wrong_app;
        sandbox.data.as_mut().unwrap().environment = Some("Sandbox".into());
        assert_eq!(
            check_app(&sandbox, Some(BUNDLE), Some(1_234_567_890)),
            Ok(())
        );

        // The summary form names the app too.
        let mut summary = n;
        summary.data = None;
        summary.summary = Some(NotificationSummary {
            bundle_id: Some(BUNDLE.into()),
            environment: Some("Production".into()),
        });
        assert_eq!(check_app(&summary, Some(BUNDLE), None), Ok(()));
    }

    #[test]
    fn environment_is_lower_cased_and_read_from_the_summary() {
        let mut n = notification("DID_RENEW", None, Some(T0));
        assert_eq!(n.environment().as_deref(), Some("production"));
        n.data.as_mut().unwrap().environment = Some("Sandbox".into());
        assert_eq!(n.environment().as_deref(), Some("sandbox"));
        n.data = None;
        n.summary = Some(NotificationSummary {
            bundle_id: Some(BUNDLE.into()),
            environment: Some("Production".into()),
        });
        assert_eq!(n.environment().as_deref(), Some("production"));
        assert_eq!(
            notification("TEST", None, None).environment().as_deref(),
            Some("production")
        );
    }

    #[test]
    fn signed_dates_and_refund_times_use_the_payload_and_the_clock() {
        let now = date_ms(T0 + 9 * DAY).unwrap();
        assert_eq!(
            detected_at(&notification("REFUND", None, Some(T0 + DAY)), now),
            date_ms(T0 + DAY).unwrap()
        );
        assert_eq!(detected_at(&notification("REFUND", None, None), now), now);
        let tx = transaction(json!({ "revocationDate": T0 + 5 * DAY }));
        assert_eq!(refund_at(&tx, now).unwrap(), date_ms(T0 + 5 * DAY).unwrap());
        let tx = transaction(json!({}));
        assert_eq!(refund_at(&tx, now).unwrap(), now);
    }

    #[test]
    fn a_first_purchase_maps_to_initial_purchase() {
        let n = notification("SUBSCRIBED", Some("INITIAL_BUY"), Some(T0));
        let tx = transaction(json!({}));
        let decision = plan_application(
            &n,
            &tx,
            None,
            Store::AppStore,
            date_ms(T0).unwrap(),
            None,
            false,
        )
        .unwrap();
        let (purchase, events) = apply(None, &decision, T0);
        assert_eq!(events, [EventType::InitialPurchase]);
        assert_eq!(purchase.store_key, "2000000001");
        assert_eq!(purchase.period_type, PeriodType::Normal);
        let ApplyDecision::Apply(plan) = decision else {
            unreachable!()
        };
        assert!(!plan.create_if_unknown);
        assert_eq!(plan.app_user_id_hint, None);
        assert!(!plan.record_refund);
    }

    #[test]
    fn a_renewal_moves_the_period_and_again_records_renewal() {
        let first_n = notification("SUBSCRIBED", Some("INITIAL_BUY"), Some(T0));
        let first = transaction(json!({}));
        let (stored, _) = apply(
            None,
            &plan_application(
                &first_n,
                &first,
                None,
                Store::AppStore,
                date_ms(T0).unwrap(),
                None,
                false,
            )
            .unwrap(),
            T0,
        );
        let renewed_tx = transaction(json!({
            "transactionId": "2000000002",
            "purchaseDate": T0 + 30 * DAY,
            "expiresDate": T0 + 60 * DAY,
            "signedDate": T0 + 30 * DAY,
        }));
        let renewed_n = notification("DID_RENEW", None, Some(T0 + 30 * DAY));
        let plan = plan_application(
            &renewed_n,
            &renewed_tx,
            None,
            Store::AppStore,
            date_ms(T0 + 30 * DAY).unwrap(),
            Some(&StoredChain::from_subscription(&stored)),
            false,
        )
        .unwrap();
        let (next, events) = apply(Some(&stored), &plan, T0 + 30 * DAY);
        assert_eq!(next.store_transaction_id, "2000000002");
        assert_eq!(
            next.expires_date.map(|date| date.timestamp_millis()),
            Some(T0 + 60 * DAY)
        );
        assert_eq!(events, [EventType::Renewal]);
    }

    #[test]
    fn a_failed_renewal_with_a_grace_period_records_a_billing_issue_and_a_cancellation() {
        let first_n = notification("SUBSCRIBED", Some("INITIAL_BUY"), Some(T0));
        let first = transaction(json!({}));
        let (stored, _) = apply(
            None,
            &plan_application(
                &first_n,
                &first,
                None,
                Store::AppStore,
                date_ms(T0).unwrap(),
                None,
                false,
            )
            .unwrap(),
            T0,
        );
        let grace_end = T0 + 46 * DAY;
        let retry = renewal_info(json!({
            "isInBillingRetryPeriod": true,
            "gracePeriodExpiresDate": grace_end,
            "expirationIntent": 2,
        }));
        let n = notification(
            "DID_FAIL_TO_RENEW",
            Some("GRACE_PERIOD"),
            Some(T0 + 30 * DAY + 60_000),
        );
        let plan = plan_application(
            &n,
            &first,
            Some(&retry),
            Store::AppStore,
            date_ms(T0 + 30 * DAY + 60_000).unwrap(),
            Some(&StoredChain::from_subscription(&stored)),
            false,
        )
        .unwrap();
        let (next, events) = apply(Some(&stored), &plan, T0 + 30 * DAY + 60_000);
        assert_eq!(events, [EventType::BillingIssue, EventType::Cancellation]);
        assert_eq!(
            next.billing_issues_detected_at
                .map(|date| date.timestamp_millis()),
            Some(T0 + 30 * DAY)
        );
        assert_eq!(
            next.grace_period_expires_date
                .map(|date| date.timestamp_millis()),
            Some(grace_end)
        );
        assert_eq!(next.to_subscription().cancel_reason, None);
        assert_eq!(
            diff_subscription(
                Some(&stored.to_subscription()),
                &next.to_subscription(),
                date_ms(T0 + 30 * DAY + 60_000).unwrap()
            )[1]
            .cancel_reason
            .as_ref()
            .map(|reason| reason.as_str()),
            Some("BILLING_ERROR")
        );
    }

    #[test]
    fn recovering_a_payment_is_a_renewal() {
        let first_n = notification("SUBSCRIBED", Some("INITIAL_BUY"), Some(T0));
        let first = transaction(json!({}));
        let retry = renewal_info(json!({
            "isInBillingRetryPeriod": true,
            "gracePeriodExpiresDate": T0 + 46 * DAY,
            "expirationIntent": 2,
        }));
        let (stored, _) = apply(
            None,
            &plan_application(
                &first_n,
                &first,
                Some(&retry),
                Store::AppStore,
                date_ms(T0 + 30 * DAY + 60_000).unwrap(),
                None,
                false,
            )
            .unwrap(),
            T0 + 30 * DAY + 60_000,
        );
        let recovered_tx = transaction(json!({
            "transactionId": "2000000004",
            "purchaseDate": T0 + 30 * DAY + 12 * 3_600_000,
            "expiresDate": T0 + 61 * DAY,
            "signedDate": T0 + 30 * DAY + 12 * 3_600_000,
        }));
        let n = notification(
            "DID_RENEW",
            Some("BILLING_RECOVERY"),
            Some(T0 + 30 * DAY + 12 * 3_600_000),
        );
        let plan = plan_application(
            &n,
            &recovered_tx,
            Some(&renewal_info(json!({}))),
            Store::AppStore,
            date_ms(T0 + 30 * DAY + 12 * 3_600_000).unwrap(),
            Some(&StoredChain::from_subscription(&stored)),
            false,
        )
        .unwrap();
        let (next, events) = apply(Some(&stored), &plan, T0 + 30 * DAY + 12 * 3_600_000);
        assert_eq!(next.billing_issues_detected_at, None);
        assert_eq!(next.unsubscribe_detected_at, None);
        assert_eq!(next.grace_period_expires_date, None);
        assert!(events.contains(&EventType::Renewal));
    }

    #[test]
    fn auto_renew_off_then_on_is_a_cancellation_then_an_uncancellation() {
        let first_n = notification("SUBSCRIBED", Some("INITIAL_BUY"), Some(T0));
        let first = transaction(json!({}));
        let (stored, _) = apply(
            None,
            &plan_application(
                &first_n,
                &first,
                None,
                Store::AppStore,
                date_ms(T0).unwrap(),
                None,
                false,
            )
            .unwrap(),
            T0,
        );
        let off_n = notification(
            "DID_CHANGE_RENEWAL_STATUS",
            Some("AUTO_RENEW_DISABLED"),
            Some(T0 + 10 * DAY),
        );
        let off = plan_application(
            &off_n,
            &first,
            Some(&renewal_info(json!({ "autoRenewStatus": 0 }))),
            Store::AppStore,
            date_ms(T0 + 10 * DAY).unwrap(),
            Some(&StoredChain::from_subscription(&stored)),
            false,
        )
        .unwrap();
        let (cancelled, events) = apply(Some(&stored), &off, T0 + 10 * DAY);
        assert_eq!(events, [EventType::Cancellation]);
        assert_eq!(
            cancelled
                .unsubscribe_detected_at
                .map(|date| date.timestamp_millis()),
            Some(T0 + 10 * DAY)
        );

        let on_n = notification(
            "DID_CHANGE_RENEWAL_STATUS",
            Some("AUTO_RENEW_ENABLED"),
            Some(T0 + 11 * DAY),
        );
        let on = plan_application(
            &on_n,
            &first,
            Some(&renewal_info(json!({ "autoRenewStatus": 1 }))),
            Store::AppStore,
            date_ms(T0 + 11 * DAY).unwrap(),
            Some(&StoredChain::from_subscription(&cancelled)),
            false,
        )
        .unwrap();
        let (again, events) = apply(Some(&cancelled), &on, T0 + 11 * DAY);
        assert_eq!(events, [EventType::Uncancellation]);
        assert_eq!(again.unsubscribe_detected_at, None);
    }

    #[test]
    fn a_refund_is_a_customer_support_cancellation_with_a_negative_price() {
        let first_n = notification("SUBSCRIBED", Some("INITIAL_BUY"), Some(T0));
        let first = transaction(json!({}));
        let (stored, _) = apply(
            None,
            &plan_application(
                &first_n,
                &first,
                None,
                Store::AppStore,
                date_ms(T0).unwrap(),
                None,
                false,
            )
            .unwrap(),
            T0,
        );
        let refund_at = T0 + 5 * DAY - 60_000;
        let refunded_tx = transaction(json!({
            "revocationDate": refund_at,
            "revocationReason": 0,
            "signedDate": T0 + 5 * DAY,
        }));
        let n = notification("REFUND", None, Some(T0 + 5 * DAY));
        let decision = plan_application(
            &n,
            &refunded_tx,
            None,
            Store::AppStore,
            date_ms(T0 + 5 * DAY).unwrap(),
            Some(&StoredChain::from_subscription(&stored)),
            false,
        )
        .unwrap();
        let ApplyDecision::Apply(plan) = &decision else {
            unreachable!()
        };
        assert!(plan.record_refund);
        let (refunded, events) = apply(Some(&stored), &decision, T0 + 5 * DAY);
        assert_eq!(events, [EventType::Cancellation]);
        assert_eq!(
            refunded.refunded_at.map(|date| date.timestamp_millis()),
            Some(refund_at)
        );
        assert_eq!(
            diff_subscription(
                Some(&stored.to_subscription()),
                &refunded.to_subscription(),
                date_ms(T0 + 5 * DAY).unwrap()
            )[0]
            .cancel_reason
            .as_ref()
            .map(|reason| reason.as_str()),
            Some("CUSTOMER_SUPPORT")
        );
        assert_eq!(
            diff_subscription(
                Some(&stored.to_subscription()),
                &refunded.to_subscription(),
                date_ms(T0 + 5 * DAY).unwrap()
            )[0]
            .is_refund,
            Some(true)
        );
    }

    #[test]
    fn a_refund_reversal_restores_access() {
        let first_n = notification("SUBSCRIBED", Some("INITIAL_BUY"), Some(T0));
        let first = transaction(json!({}));
        let (stored, _) = apply(
            None,
            &plan_application(
                &first_n,
                &first,
                None,
                Store::AppStore,
                date_ms(T0).unwrap(),
                None,
                false,
            )
            .unwrap(),
            T0,
        );
        let refunded_tx = transaction(json!({
            "revocationDate": T0 + 5 * DAY - 60_000,
            "revocationReason": 0,
            "signedDate": T0 + 5 * DAY,
        }));
        let refund = plan_application(
            &notification("REFUND", None, Some(T0 + 5 * DAY)),
            &refunded_tx,
            None,
            Store::AppStore,
            date_ms(T0 + 5 * DAY).unwrap(),
            Some(&StoredChain::from_subscription(&stored)),
            false,
        )
        .unwrap();
        let (refunded, _) = apply(Some(&stored), &refund, T0 + 5 * DAY);

        let reversed_tx = transaction(json!({}));
        let reversed = plan_application(
            &notification("REFUND_REVERSED", None, Some(T0 + 6 * DAY)),
            &reversed_tx,
            None,
            Store::AppStore,
            date_ms(T0 + 6 * DAY).unwrap(),
            Some(&StoredChain::from_subscription(&refunded)),
            false,
        )
        .unwrap();
        let (restored, events) = apply(Some(&refunded), &reversed, T0 + 6 * DAY);
        assert_eq!(events, [EventType::RefundReversed]);
        assert_eq!(restored.refunded_at, None);
        assert_eq!(
            restored.expires_date.map(|date| date.timestamp_millis()),
            Some(T0 + 30 * DAY)
        );
    }

    #[test]
    fn an_upgrade_is_a_product_change() {
        let first_n = notification("SUBSCRIBED", Some("INITIAL_BUY"), Some(T0));
        let first = transaction(json!({}));
        let (stored, _) = apply(
            None,
            &plan_application(
                &first_n,
                &first,
                None,
                Store::AppStore,
                date_ms(T0).unwrap(),
                None,
                false,
            )
            .unwrap(),
            T0,
        );
        let upgraded_tx = transaction(json!({
            "transactionId": "2000000005",
            "productId": "pro_annual",
            "purchaseDate": T0 + 10 * DAY,
            "expiresDate": T0 + 375 * DAY,
            "price": 59990,
            "signedDate": T0 + 10 * DAY,
        }));
        let plan = plan_application(
            &notification(
                "DID_CHANGE_RENEWAL_PREF",
                Some("UPGRADE"),
                Some(T0 + 10 * DAY),
            ),
            &upgraded_tx,
            Some(&renewal_info(
                json!({ "productId": "pro_annual", "autoRenewProductId": "pro_annual" }),
            )),
            Store::AppStore,
            date_ms(T0 + 10 * DAY).unwrap(),
            Some(&StoredChain::from_subscription(&stored)),
            false,
        )
        .unwrap();
        let (next, events) = apply(Some(&stored), &plan, T0 + 10 * DAY);
        assert_eq!(next.product_identifier, "pro_annual");
        assert!(events.contains(&EventType::ProductChange));
    }

    #[test]
    fn a_downgrade_only_schedules_the_next_product() {
        let first_n = notification("SUBSCRIBED", Some("INITIAL_BUY"), Some(T0));
        let first = transaction(json!({}));
        let (stored, _) = apply(
            None,
            &plan_application(
                &first_n,
                &first,
                None,
                Store::AppStore,
                date_ms(T0).unwrap(),
                None,
                false,
            )
            .unwrap(),
            T0,
        );
        let plan = plan_application(
            &notification(
                "DID_CHANGE_RENEWAL_PREF",
                Some("DOWNGRADE"),
                Some(T0 + 10 * DAY),
            ),
            &first,
            Some(&renewal_info(json!({ "autoRenewProductId": "pro_weekly" }))),
            Store::AppStore,
            date_ms(T0 + 10 * DAY).unwrap(),
            Some(&StoredChain::from_subscription(&stored)),
            false,
        )
        .unwrap();
        let (next, _) = apply(Some(&stored), &plan, T0 + 10 * DAY);
        assert_eq!(next.product_identifier, "pro_monthly");
        assert_eq!(next.auto_renew_product_id.as_deref(), Some("pro_weekly"));
    }

    #[test]
    fn a_price_increase_records_each_consent_state_once() {
        let first_n = notification("SUBSCRIBED", Some("INITIAL_BUY"), Some(T0));
        let first = transaction(json!({}));
        let (stored, _) = apply(
            None,
            &plan_application(
                &first_n,
                &first,
                None,
                Store::AppStore,
                date_ms(T0).unwrap(),
                None,
                false,
            )
            .unwrap(),
            T0,
        );
        let pending = plan_application(
            &notification("PRICE_INCREASE", Some("PENDING"), Some(T0 + DAY)),
            &first,
            None,
            Store::AppStore,
            date_ms(T0 + DAY).unwrap(),
            Some(&StoredChain::from_subscription(&stored)),
            false,
        )
        .unwrap();
        let (with_pending, events) = apply(Some(&stored), &pending, T0 + DAY);
        assert_eq!(events, [EventType::PriceIncreaseConsentRequired]);

        let still_pending = plan_application(
            &notification("PRICE_INCREASE", Some("PENDING"), Some(T0 + 2 * DAY)),
            &first,
            None,
            Store::AppStore,
            date_ms(T0 + 2 * DAY).unwrap(),
            Some(&StoredChain::from_subscription(&with_pending)),
            false,
        )
        .unwrap();
        let (_, events) = apply(Some(&with_pending), &still_pending, T0 + 2 * DAY);
        assert!(events.is_empty());

        let accepted = plan_application(
            &notification("PRICE_INCREASE", Some("ACCEPTED"), Some(T0 + 3 * DAY)),
            &first,
            None,
            Store::AppStore,
            date_ms(T0 + 3 * DAY).unwrap(),
            Some(&StoredChain::from_subscription(&with_pending)),
            false,
        )
        .unwrap();
        let (_, events) = apply(Some(&with_pending), &accepted, T0 + 3 * DAY);
        assert_eq!(events, [EventType::PriceIncreaseConsentApproved]);
    }

    #[test]
    fn an_expiry_with_a_new_product_extension_keeps_the_period() {
        let first_n = notification("SUBSCRIBED", Some("INITIAL_BUY"), Some(T0));
        let first = transaction(json!({}));
        let (stored, _) = apply(
            None,
            &plan_application(
                &first_n,
                &first,
                None,
                Store::AppStore,
                date_ms(T0).unwrap(),
                None,
                false,
            )
            .unwrap(),
            T0,
        );
        let extended_tx =
            transaction(json!({ "expiresDate": T0 + 37 * DAY, "signedDate": T0 + DAY }));
        let plan = plan_application(
            &notification("RENEWAL_EXTENDED", None, Some(T0 + DAY)),
            &extended_tx,
            None,
            Store::AppStore,
            date_ms(T0 + DAY).unwrap(),
            Some(&StoredChain::from_subscription(&stored)),
            false,
        )
        .unwrap();
        let (next, events) = apply(Some(&stored), &plan, T0 + DAY);
        assert_eq!(events, [EventType::SubscriptionExtended]);
        assert_eq!(
            next.expires_date.map(|date| date.timestamp_millis()),
            Some(T0 + 37 * DAY)
        );
    }

    #[test]
    fn an_older_period_never_rolls_the_chain_back() {
        let stored = VerifiedSubscription {
            store: Store::AppStore,
            store_key: "2000000001".into(),
            product_identifier: "pro_monthly".into(),
            product_plan_identifier: None,
            is_sandbox: false,
            purchase_date: date_ms(T0 + 30 * DAY).unwrap(),
            original_purchase_date: date_ms(T0).unwrap(),
            expires_date: date_ms(T0 + 60 * DAY).ok(),
            period_type: PeriodType::Normal,
            ownership_type: fr_core::OwnershipType::Purchased,
            unsubscribe_detected_at: None,
            billing_issues_detected_at: None,
            grace_period_expires_date: None,
            refunded_at: None,
            store_transaction_id: "2000000002".into(),
            original_transaction_id: "2000000001".into(),
            price: None,
            country_code: None,
            auto_renew_product_id: None,
            price_increase_status: crate::apple::map::Reported::Unstated,
            cancel_reason: crate::apple::map::Reported::Unstated,
            offer_type: None,
            offer_id: None,
            eligible_win_back_offer_ids: crate::apple::map::Reported::Unstated,
            app_account_token: None,
            revocation_reason: None,
            replaces_store_key: None,
            replaced_expires_date: None,
            auto_resume_date: None,
            chain_transaction_ids: Vec::new(),
            replaced_order_ids: Vec::new(),
            plan_and_offer_unstated: false,
        };
        let older_tx = transaction(json!({
            "revocationDate": T0 + 35 * DAY,
            "signedDate": T0 + 35 * DAY,
        }));
        let decision = plan_application(
            &notification("REFUND", None, Some(T0 + 35 * DAY)),
            &older_tx,
            None,
            Store::AppStore,
            date_ms(T0 + 35 * DAY).unwrap(),
            Some(&StoredChain::from_subscription(&stored)),
            false,
        )
        .unwrap();
        assert_eq!(
            decision,
            ApplyDecision::OlderPeriod {
                record_refund: true
            }
        );
        // The same transaction id is not "older": a refreshed notification applies.
        let same = plan_application(
            &notification("DID_RENEW", None, Some(T0 + 30 * DAY)),
            &transaction(json!({
                "transactionId": "2000000002",
                "purchaseDate": T0 + 30 * DAY,
                "expiresDate": T0 + 60 * DAY,
            })),
            None,
            Store::AppStore,
            date_ms(T0 + 30 * DAY).unwrap(),
            Some(&StoredChain::from_subscription(&stored)),
            false,
        )
        .unwrap();
        assert!(matches!(same, ApplyDecision::Apply(_)));
    }

    #[test]
    fn an_unknown_purchase_plan_keeps_the_tracking_and_app_user_hint() {
        let n = notification("SUBSCRIBED", Some("INITIAL_BUY"), Some(T0));
        let tx = transaction(json!({ "appAccountToken": "3f1c2a52-6f4e-4a8e-9f0e-0b8a5b1a7c11" }));
        let plan = plan_application(
            &n,
            &tx,
            None,
            Store::AppStore,
            date_ms(T0).unwrap(),
            None,
            true,
        )
        .unwrap();
        let ApplyDecision::Apply(plan) = plan else {
            unreachable!()
        };
        assert!(plan.create_if_unknown);
        assert_eq!(
            plan.app_user_id_hint.as_deref(),
            Some("3f1c2a52-6f4e-4a8e-9f0e-0b8a5b1a7c11")
        );
    }

    #[test]
    fn a_one_time_charge_maps_to_a_non_renewing_purchase() {
        let n = notification("ONE_TIME_CHARGE", None, Some(T0));
        let tx = transaction(json!({
            "transactionId": "3000000002",
            "productId": "coins_100",
            "type": "Consumable",
            "expiresDate": null,
            "appAccountToken": "8d5c6f7e-1111-4222-8333-944455556666",
        }));
        let decision = plan_application(
            &n,
            &tx,
            None,
            Store::AppStore,
            date_ms(T0).unwrap(),
            None,
            true,
        )
        .unwrap();
        let ApplyDecision::Apply(plan) = decision else {
            unreachable!()
        };
        match &plan.purchase {
            VerifiedPurchase::NonSubscription(purchase) => {
                assert_eq!(purchase.store_transaction_id, "3000000002");
                assert!(purchase.is_consumable);
                assert_eq!(
                    plan.app_user_id_hint.as_deref(),
                    Some("8d5c6f7e-1111-4222-8333-944455556666")
                );
            }
            VerifiedPurchase::Subscription(_) => panic!("a one-time purchase"),
        }
        assert_eq!(plan.purchase.kind().as_str(), "non_subscription");
    }

    #[test]
    fn decoding_a_body_reports_missing_json_and_payload() {
        assert_eq!(
            decode_signed_payload("{nope"),
            Err(NotificationError::NotJson)
        );
        assert_eq!(
            decode_signed_payload("{}"),
            Err(NotificationError::MissingSignedPayload)
        );
        assert_eq!(
            decode_signed_payload(r#"{"signedPayload":""}"#),
            Err(NotificationError::MissingSignedPayload)
        );
        assert_eq!(
            decode_signed_payload(r#"{"signedPayload":"a.b.c"}"#).as_deref(),
            Ok("a.b.c")
        );
    }

    #[test]
    fn the_stored_chain_reads_the_core_subscription() {
        let purchase = transaction(json!({}));
        let n = notification("SUBSCRIBED", Some("INITIAL_BUY"), Some(T0));
        let decision = plan_application(
            &n,
            &purchase,
            None,
            Store::AppStore,
            date_ms(T0).unwrap(),
            None,
            false,
        )
        .unwrap();
        let ApplyDecision::Apply(plan) = decision else {
            unreachable!()
        };
        let subscription = subscription(&plan.purchase);
        let chain = StoredChain::from_core(&subscription.to_subscription());
        assert_eq!(chain, StoredChain::from_subscription(subscription));
    }

    #[test]
    fn the_stored_chain_carries_detection_times() {
        let purchase = transaction(json!({}));
        let n = notification("SUBSCRIBED", Some("INITIAL_BUY"), Some(T0));
        let decision = plan_application(
            &n,
            &purchase,
            None,
            Store::AppStore,
            date_ms(T0).unwrap(),
            None,
            false,
        )
        .unwrap();
        let ApplyDecision::Apply(plan) = decision else {
            unreachable!()
        };
        let subscription = subscription(&plan.purchase);
        let chain = StoredChain::from_subscription(subscription);
        assert_eq!(chain.purchase_date_ms, T0);
        assert_eq!(chain.store_transaction_id.as_deref(), Some("2000000001"));
        assert_eq!(chain.detection(), PreviousDetection::default());
    }
}
