//! Fixtures shared by the Google tests: Play payloads shaped like the fake Google in
//! `apps/server/test/google-helpers.ts`, and a catalog like the contract harness.

use chrono::{DateTime, Duration, TimeZone, Utc};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::google::api::{ProductPurchase, SubscriptionPurchaseV2};
use crate::google::map::{CatalogMap, MapContext, VerifiedSubscription, map_subscription};

/// `2026-09-01T12:00:00Z`, the tests' clock.
pub fn t0() -> DateTime<Utc> {
    utc(2026, 9, 1, 12)
}

pub fn utc(year: i32, month: u32, day: u32, hour: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(year, month, day, hour, 0, 0)
        .single()
        .expect("a valid UTC date")
}

pub fn at(days: i64) -> DateTime<Utc> {
    t0() + Duration::days(days)
}

/// A Play timestamp (`toISOString()` with three fractional digits).
pub fn stamp(date: DateTime<Utc>) -> String {
    date.to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

pub fn millis(date: DateTime<Utc>) -> String {
    date.timestamp_millis().to_string()
}

pub fn from_value<T: DeserializeOwned>(value: Value) -> T {
    serde_json::from_value(value).expect("the fixture matches the Play shape")
}

/// `purchases.subscriptionsv2` as Google answers it for an active monthly purchase.
pub fn subscription_value(order: &str, start: DateTime<Utc>, expiry: DateTime<Utc>) -> Value {
    json!({
        "kind": "androidpublisher#subscriptionPurchaseV2",
        "regionCode": "US",
        "startTime": stamp(start),
        "subscriptionState": "SUBSCRIPTION_STATE_ACTIVE",
        "latestOrderId": order,
        "acknowledgementState": "ACKNOWLEDGEMENT_STATE_PENDING",
        "lineItems": [{
            "productId": "pro",
            "expiryTime": stamp(expiry),
            "latestSuccessfulOrderId": order,
            "autoRenewingPlan": {
                "autoRenewEnabled": true,
                "recurringPrice": {"currencyCode": "USD", "units": "9", "nanos": 990000000}
            },
            "offerDetails": {"basePlanId": "monthly", "offerTags": []}
        }]
    })
}

pub fn subscription(
    order: &str,
    start: DateTime<Utc>,
    expiry: DateTime<Utc>,
) -> SubscriptionPurchaseV2 {
    from_value(subscription_value(order, start, expiry))
}

/// `purchases.products` as Google answers it for a completed purchase.
pub fn product_value(order: Option<&str>, purchase_time: DateTime<Utc>) -> Value {
    let mut value = json!({
        "purchaseTimeMillis": millis(purchase_time),
        "purchaseState": 0,
        "acknowledgementState": 0,
        "regionCode": "US",
    });
    if let Some(order) = order {
        value["orderId"] = json!(order);
    }
    value
}

pub fn product(value: Value) -> ProductPurchase {
    from_value(value)
}

/// The products of the contract harness: `pro`/`premium` monthly subscriptions, `coins_100` a
/// consumable and `lifetime_unlock` a non-consumable.
pub fn catalog() -> CatalogMap {
    CatalogMap::new()
        .with_product("pro", "subscription", Some("P1M"))
        .with_product("premium", "subscription", Some("P1M"))
        .with_product("coins_100", "consumable", None)
        .with_product("lifetime_unlock", "non_consumable", None)
}

/// Maps a subscription with the test catalog and store key `tok_pro_1`.
pub fn mapped(subscription: &SubscriptionPurchaseV2, now: DateTime<Utc>) -> VerifiedSubscription {
    map_subscription(
        subscription,
        "tok_pro_1",
        MapContext {
            catalog: &catalog(),
            now,
            posted: None,
        },
    )
    .expect("maps")
}
