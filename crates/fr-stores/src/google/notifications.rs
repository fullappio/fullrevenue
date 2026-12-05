//! Google Play real-time developer notifications (Pub/Sub push payloads).
//!
//! Ported from `apps/server/src/stores/google/notifications.ts`: the base64 JSON inside a Pub/Sub
//! message and Google's notification type mapping. Signature/token verification lives in
//! [`crate::google_oidc`]; the purchase sync path is [`crate::google::sync`]. This module is pure
//! and runs on wasm.

use base64::Engine;
use serde::{Deserialize, Serialize};

/// The developer notification carried in a Pub/Sub message's `data` field.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct DeveloperNotification {
    pub version: Option<String>,
    pub package_name: Option<String>,
    pub event_time_millis: Option<String>,
    pub subscription_notification: Option<SubscriptionNotification>,
    pub one_time_product_notification: Option<OneTimeProductNotification>,
    pub voided_purchase_notification: Option<VoidedPurchaseNotification>,
    pub test_notification: Option<TestNotification>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SubscriptionNotification {
    pub version: Option<String>,
    pub notification_type: i64,
    pub purchase_token: String,
    pub subscription_id: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct OneTimeProductNotification {
    pub version: Option<String>,
    pub notification_type: i64,
    pub purchase_token: String,
    pub sku: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct VoidedPurchaseNotification {
    pub purchase_token: Option<String>,
    pub order_id: Option<String>,
    pub product_type: Option<i64>,
    pub refund_type: Option<i64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TestNotification {
    pub version: Option<String>,
}

/// Google's `subscriptionNotification.notificationType` values.
pub const SUBSCRIPTION_NOTIFICATION_TYPES: &[(i64, &str)] = &[
    (1, "SUBSCRIPTION_RECOVERED"),
    (2, "SUBSCRIPTION_RENEWED"),
    (3, "SUBSCRIPTION_CANCELED"),
    (4, "SUBSCRIPTION_PURCHASED"),
    (5, "SUBSCRIPTION_ON_HOLD"),
    (6, "SUBSCRIPTION_IN_GRACE_PERIOD"),
    (7, "SUBSCRIPTION_RESTARTED"),
    (8, "SUBSCRIPTION_PRICE_CHANGE_CONFIRMED"),
    (9, "SUBSCRIPTION_DEFERRED"),
    (10, "SUBSCRIPTION_PAUSED"),
    (11, "SUBSCRIPTION_PAUSE_SCHEDULE_CHANGED"),
    (12, "SUBSCRIPTION_REVOKED"),
    (13, "SUBSCRIPTION_EXPIRED"),
    (17, "SUBSCRIPTION_ITEMS_CHANGED"),
    (18, "SUBSCRIPTION_CANCELLATION_SCHEDULED"),
    (19, "SUBSCRIPTION_PRICE_CHANGE_UPDATED"),
    (20, "SUBSCRIPTION_PENDING_PURCHASE_CANCELED"),
    (22, "SUBSCRIPTION_PRICE_STEP_UP_CONSENT_UPDATED"),
];

const ONE_TIME_TYPES: &[(i64, &str)] = &[
    (1, "ONE_TIME_PRODUCT_PURCHASED"),
    (2, "ONE_TIME_PRODUCT_CANCELED"),
];

/// `typeOf` in the TypeScript: the FullRevenue event type and the store subtype (subscription id,
/// SKU or product type). `None` for a notification with no event.
pub fn notification_type(n: Option<&DeveloperNotification>) -> (Option<String>, Option<String>) {
    let Some(n) = n else {
        return (None, None);
    };
    if n.test_notification.is_some() {
        return (Some("TEST".into()), None);
    }
    if let Some(sub) = &n.subscription_notification {
        let name = SUBSCRIPTION_NOTIFICATION_TYPES
            .iter()
            .find(|(id, _)| *id == sub.notification_type)
            .map(|(_, name)| (*name).to_owned())
            .unwrap_or_else(|| format!("SUBSCRIPTION_{}", sub.notification_type));
        return (Some(name), sub.subscription_id.clone());
    }
    if let Some(one) = &n.one_time_product_notification {
        let name = ONE_TIME_TYPES
            .iter()
            .find(|(id, _)| *id == one.notification_type)
            .map(|(_, name)| (*name).to_owned())
            .unwrap_or_else(|| format!("ONE_TIME_PRODUCT_{}", one.notification_type));
        return (Some(name), one.sku.clone());
    }
    if let Some(voided) = &n.voided_purchase_notification {
        return (
            Some("VOIDED_PURCHASE".into()),
            Some(if voided.product_type == Some(2) {
                "one_time".into()
            } else {
                "subscription".into()
            }),
        );
    }
    (Some("UNKNOWN".into()), None)
}

/// `decodeData` in the TypeScript: the `data` field is base64url JSON. Invalid input is `None`,
/// never a panic; a payload that is not an object is `None`.
pub fn decode_pubsub_data(data: &str) -> Option<DeveloperNotification> {
    if data.is_empty() {
        return None;
    }
    let normalized = data.replace('-', "+").replace('_', "/");
    // Pub/Sub uses base64url without padding; `atob` in the TypeScript accepts both alphabets.
    // Normalise the URL alphabet and decode without requiring padding.
    let bytes = base64::engine::general_purpose::STANDARD_NO_PAD
        .decode(normalized.trim_end_matches('='))
        .ok()?;
    let value: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    if !value.is_object() {
        return None;
    }
    serde_json::from_value(value).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn b64(json: &str) -> String {
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(json.as_bytes())
    }

    #[test]
    fn decodes_a_subscription_notification() {
        let json = r#"{"version":"1.0","packageName":"com.app","eventTimeMillis":"1700000000000","subscriptionNotification":{"version":"1.0","notificationType":4,"purchaseToken":"tok","subscriptionId":"sub_monthly"}}"#;
        let n = decode_pubsub_data(&b64(json)).expect("decodes");
        assert_eq!(n.package_name.as_deref(), Some("com.app"));
        assert_eq!(
            notification_type(Some(&n)),
            (
                Some("SUBSCRIPTION_PURCHASED".into()),
                Some("sub_monthly".into())
            )
        );
    }

    #[test]
    fn decodes_one_time_voided_and_test_notifications() {
        let one = decode_pubsub_data(&b64(
            r#"{"oneTimeProductNotification":{"notificationType":1,"purchaseToken":"t","sku":"coins"}}"#,
        ))
        .unwrap();
        assert_eq!(
            notification_type(Some(&one)),
            (
                Some("ONE_TIME_PRODUCT_PURCHASED".into()),
                Some("coins".into())
            )
        );
        let voided = decode_pubsub_data(&b64(
            r#"{"voidedPurchaseNotification":{"purchaseToken":"t","orderId":"o","productType":2}}"#,
        ))
        .unwrap();
        assert_eq!(
            notification_type(Some(&voided)),
            (Some("VOIDED_PURCHASE".into()), Some("one_time".into()))
        );
        let test = decode_pubsub_data(&b64(r#"{"testNotification":{"version":"1.0"}}"#)).unwrap();
        assert_eq!(notification_type(Some(&test)), (Some("TEST".into()), None));
    }

    #[test]
    fn unknown_notification_types_keep_googles_number() {
        let n = decode_pubsub_data(&b64(
            r#"{"subscriptionNotification":{"notificationType":99,"purchaseToken":"t"}}"#,
        ))
        .unwrap();
        assert_eq!(
            notification_type(Some(&n)).0.as_deref(),
            Some("SUBSCRIPTION_99")
        );
        let n = decode_pubsub_data(&b64(
            r#"{"oneTimeProductNotification":{"notificationType":7,"purchaseToken":"t"}}"#,
        ))
        .unwrap();
        assert_eq!(
            notification_type(Some(&n)).0.as_deref(),
            Some("ONE_TIME_PRODUCT_7")
        );
    }

    #[test]
    fn invalid_input_is_none_not_a_panic() {
        assert!(decode_pubsub_data("").is_none());
        assert!(decode_pubsub_data("not base64!").is_none());
        assert!(decode_pubsub_data(&b64("not json")).is_none());
        assert!(decode_pubsub_data(&b64("[1,2,3]")).is_none());
    }
}
