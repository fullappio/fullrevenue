//! The JSON shape of `GET /v1/subscribers/{id}` (and receipts, identify, redeem), matching the SDK
//! decoders (`customer-info.ts`).
//!
//! This module is the translation layer: the domain model holds `DateTime`s and `Option`s, while the
//! wire keeps every key of the TypeScript object — including explicit `null`s — and formats dates with
//! [`crate::dates::RcDate`] (second precision, `Z`). Keys the TypeScript code omits
//! (`product_plan_identifier`, `subscriber_attributes`) are the only ones skipped.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::dates::RcDate;
use crate::entitlements::compute_entitlements;
use crate::types::{
    CustomerState, EntitlementMap, NonSubscription, OwnershipType, PeriodType, Store, Subscription,
};

/// Options of `buildCustomerInfo`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CustomerInfoOptions {
    /// Include `subscriber.subscriber_attributes` (the receipt path does not).
    pub include_attributes: bool,
}

/// The customer info response.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CustomerInfoJson {
    pub request_date: RcDate,
    pub request_date_ms: i64,
    pub subscriber: SubscriberJson,
}

/// The `subscriber` object.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SubscriberJson {
    pub entitlements: BTreeMap<String, EntitlementJson>,
    pub first_seen: RcDate,
    pub last_seen: RcDate,
    pub management_url: Option<String>,
    pub non_subscriptions: BTreeMap<String, Vec<NonSubscriptionJson>>,
    pub original_app_user_id: String,
    pub original_application_version: Option<String>,
    pub original_purchase_date: Option<RcDate>,
    pub other_purchases: BTreeMap<String, OtherPurchaseJson>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subscriber_attributes: Option<BTreeMap<String, AttributeJson>>,
    pub subscriptions: BTreeMap<String, SubscriptionJson>,
}

/// One entry of `subscriber.entitlements`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EntitlementJson {
    pub expires_date: Option<RcDate>,
    pub grace_period_expires_date: Option<RcDate>,
    pub product_identifier: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub product_plan_identifier: Option<String>,
    pub purchase_date: RcDate,
}

/// One entry of `subscriber.subscriptions`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SubscriptionJson {
    pub auto_resume_date: Option<RcDate>,
    pub billing_issues_detected_at: Option<RcDate>,
    pub display_name: Option<String>,
    pub expires_date: Option<RcDate>,
    pub grace_period_expires_date: Option<RcDate>,
    pub is_sandbox: bool,
    pub management_url: Option<String>,
    pub original_purchase_date: RcDate,
    #[serde(default = "default_ownership_type")]
    pub ownership_type: OwnershipType,
    pub period_type: PeriodType,
    pub purchase_date: RcDate,
    pub refunded_at: Option<RcDate>,
    pub store: Store,
    pub store_transaction_id: Option<String>,
    pub unsubscribe_detected_at: Option<RcDate>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub product_plan_identifier: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub price: Option<PriceJson>,
}

/// RevenueCat omits `ownership_type` in several real responses; the SDK's own default is PURCHASED
/// (`customer-info.ts`: `s.ownershipType ?? "PURCHASED"`), so the wire type keeps that default.
fn default_ownership_type() -> OwnershipType {
    OwnershipType::Purchased
}

/// A price inside customer info: amount and currency only (the tax stays in the ledger).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PriceJson {
    pub amount: f64,
    pub currency: String,
}

/// One entry of `subscriber.non_subscriptions`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NonSubscriptionJson {
    pub display_name: Option<String>,
    pub id: String,
    pub is_sandbox: bool,
    pub original_purchase_date: RcDate,
    pub purchase_date: RcDate,
    pub store: Store,
    pub store_transaction_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub price: Option<PriceJson>,
}

/// An entry of `subscriber.other_purchases` (reserved for stores that report purchases elsewhere).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OtherPurchaseJson {
    pub purchase_date: RcDate,
}

/// An entry of `subscriber.subscriber_attributes`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AttributeJson {
    pub value: Option<String>,
    pub updated_at_ms: i64,
}

/// Builds the customer info response.
///
/// Subscriptions: one entry per product, the latest subscription for that product. Non-subscriptions:
/// arrays ordered oldest first (the SDK treats the last element as the latest). `now` is the request
/// time; the core never reads a clock.
pub fn build_customer_info(
    state: &CustomerState,
    map: &EntitlementMap,
    now: DateTime<Utc>,
    opts: CustomerInfoOptions,
) -> CustomerInfoJson {
    let mut latest_by_product: BTreeMap<&str, &Subscription> = BTreeMap::new();
    for s in &state.subscriptions {
        let key = s.product_identifier.as_str();
        match latest_by_product.get(key) {
            Some(current) if current.purchase_date >= s.purchase_date => {}
            _ => {
                latest_by_product.insert(key, s);
            }
        }
    }
    let subscriptions = latest_by_product
        .into_iter()
        .map(|(product, s)| (product.to_owned(), subscription_json(s)))
        .collect();

    let mut ordered: Vec<&NonSubscription> = state.non_subscriptions.iter().collect();
    ordered.sort_by_key(|p| p.purchase_date);
    let mut non_subscriptions: BTreeMap<String, Vec<NonSubscriptionJson>> = BTreeMap::new();
    for p in ordered {
        non_subscriptions
            .entry(p.product_identifier.clone())
            .or_default()
            .push(non_subscription_json(p));
    }

    let entitlements = compute_entitlements(state, map)
        .into_iter()
        .map(|e| {
            let json = EntitlementJson {
                expires_date: e.expires_date.map(RcDate),
                grace_period_expires_date: e.grace_period_expires_date.map(RcDate),
                product_identifier: e.product_identifier,
                product_plan_identifier: e
                    .product_plan_identifier
                    .filter(|identifier| !identifier.is_empty()),
                purchase_date: RcDate(e.purchase_date),
            };
            (e.identifier, json)
        })
        .collect();

    let subscriber_attributes = opts.include_attributes.then(|| {
        state
            .attributes
            .iter()
            .map(|(key, value)| {
                (
                    key.clone(),
                    AttributeJson {
                        value: value.value.clone(),
                        updated_at_ms: value.updated_at_ms,
                    },
                )
            })
            .collect()
    });

    CustomerInfoJson {
        request_date: RcDate(now),
        request_date_ms: now.timestamp_millis(),
        subscriber: SubscriberJson {
            entitlements,
            first_seen: RcDate(state.first_seen),
            last_seen: RcDate(state.last_seen),
            management_url: state.management_url.clone(),
            non_subscriptions,
            original_app_user_id: state.original_app_user_id.clone(),
            original_application_version: state.original_application_version.clone(),
            original_purchase_date: state.original_purchase_date.map(RcDate),
            other_purchases: BTreeMap::new(),
            subscriber_attributes,
            subscriptions,
        },
    }
}

fn subscription_json(s: &Subscription) -> SubscriptionJson {
    SubscriptionJson {
        auto_resume_date: s.auto_resume_date.map(RcDate),
        billing_issues_detected_at: s.billing_issues_detected_at.map(RcDate),
        display_name: s.display_name.clone(),
        expires_date: s.expires_date.map(RcDate),
        grace_period_expires_date: s.grace_period_expires_date.map(RcDate),
        is_sandbox: s.is_sandbox,
        management_url: s.management_url.clone(),
        original_purchase_date: RcDate(s.original_purchase_date),
        ownership_type: s.ownership_type.unwrap_or(OwnershipType::Purchased),
        period_type: s.period_type,
        purchase_date: RcDate(s.purchase_date),
        refunded_at: s.refunded_at.map(RcDate),
        store: s.store,
        store_transaction_id: s.store_transaction_id.clone(),
        unsubscribe_detected_at: s.unsubscribe_detected_at.map(RcDate),
        product_plan_identifier: s
            .product_plan_identifier
            .clone()
            .filter(|identifier| !identifier.is_empty()),
        price: s.price.as_ref().map(|price| PriceJson {
            amount: price.amount,
            currency: price.currency.clone(),
        }),
    }
}

fn non_subscription_json(p: &NonSubscription) -> NonSubscriptionJson {
    NonSubscriptionJson {
        display_name: p.display_name.clone(),
        id: p.id.clone(),
        is_sandbox: p.is_sandbox,
        original_purchase_date: RcDate(p.original_purchase_date.unwrap_or(p.purchase_date)),
        purchase_date: RcDate(p.purchase_date),
        store: p.store,
        store_transaction_id: p.store_transaction_id.clone(),
        price: p.price.as_ref().map(|price| PriceJson {
            amount: price.amount,
            currency: price.currency.clone(),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{AttributeValue, EntitlementMap, Price, Subscription};
    use serde_json::json;

    fn d(value: &str) -> DateTime<Utc> {
        crate::dates::parse_iso(value).unwrap()
    }

    fn catalog() -> EntitlementMap {
        let mut map = EntitlementMap::new();
        map.insert("pro".into(), vec!["pro:upFront".into()]);
        map
    }

    fn subscription() -> Subscription {
        let mut s = Subscription::new(
            "pro",
            Store::AppStore,
            d("2026-01-01T00:00:00.123Z"),
            d("2025-12-01T00:00:00Z"),
            Some(d("2026-02-01T00:00:00Z")),
            PeriodType::Normal,
        );
        s.store_transaction_id = Some("t1".into());
        s.price = Some(Price {
            amount: 9.99,
            currency: "USD".into(),
            tax: Some(1.6),
        });
        s
    }

    #[test]
    fn builds_the_wire_shape_with_null_keys_and_second_precision_dates() {
        let now = d("2026-01-15T12:00:00.500Z");
        let mut state = CustomerState::new(
            "user-1",
            d("2025-12-01T00:00:00Z"),
            d("2026-01-15T00:00:00Z"),
        );
        state.subscriptions.push(subscription());

        let info = build_customer_info(&state, &catalog(), now, CustomerInfoOptions::default());
        let value = serde_json::to_value(&info).unwrap();

        assert_eq!(value["request_date"], json!("2026-01-15T12:00:00Z"));
        assert_eq!(value["request_date_ms"], json!(now.timestamp_millis()));
        let sub = &value["subscriber"]["subscriptions"]["pro"];
        assert_eq!(sub["purchase_date"], json!("2026-01-01T00:00:00Z"));
        assert_eq!(sub["original_purchase_date"], json!("2025-12-01T00:00:00Z"));
        assert_eq!(sub["expires_date"], json!("2026-02-01T00:00:00Z"));
        // Keys the TypeScript object always writes are present as null.
        assert_eq!(sub["refunded_at"], json!(null));
        assert_eq!(sub["auto_resume_date"], json!(null));
        assert_eq!(sub["store_transaction_id"], json!("t1"));
        assert_eq!(sub["ownership_type"], json!("PURCHASED"));
        assert_eq!(sub["period_type"], json!("normal"));
        assert_eq!(sub["store"], json!("app_store"));
        // No billing plan: the key is omitted, not null.
        assert!(sub.get("product_plan_identifier").is_none());
        // Price carries amount and currency only.
        assert_eq!(sub["price"], json!({ "amount": 9.99, "currency": "USD" }));
        // Attributes are not included by default.
        assert!(value["subscriber"].get("subscriber_attributes").is_none());
        assert_eq!(value["subscriber"]["other_purchases"], json!({}));
        assert_eq!(
            value["subscriber"]["entitlements"]["pro"]["purchase_date"],
            json!("2026-01-01T00:00:00Z")
        );
        assert_eq!(
            value["subscriber"]["entitlements"]["pro"]["expires_date"],
            json!("2026-02-01T00:00:00Z")
        );
        assert_eq!(
            value["subscriber"]["entitlements"]["pro"]["grace_period_expires_date"],
            json!(null)
        );
    }

    #[test]
    fn keeps_the_latest_subscription_per_product_and_sorts_product_keys() {
        let mut state =
            CustomerState::new("u", d("2026-01-01T00:00:00Z"), d("2026-01-01T00:00:00Z"));
        let older = subscription();
        let mut newer = subscription();
        newer.purchase_date = d("2026-01-02T00:00:00Z");
        newer.store_transaction_id = Some("t2".into());
        state.subscriptions.push(older);
        state.subscriptions.push(newer.clone());
        let mut other = Subscription::new(
            "alpha",
            Store::PlayStore,
            d("2026-01-01T00:00:00Z"),
            d("2026-01-01T00:00:00Z"),
            Some(d("2026-02-01T00:00:00Z")),
            PeriodType::Normal,
        );
        other.product_plan_identifier = Some("monthly".into());
        state.subscriptions.push(other);

        let info = build_customer_info(
            &state,
            &EntitlementMap::new(),
            d("2026-01-03T00:00:00Z"),
            CustomerInfoOptions::default(),
        );
        let value = serde_json::to_value(&info).unwrap();
        assert_eq!(
            value["subscriber"]["subscriptions"]["pro"]["store_transaction_id"],
            json!("t2")
        );
        let keys: Vec<&str> = value["subscriber"]["subscriptions"]
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(keys, ["alpha", "pro"]);
        assert_eq!(
            value["subscriber"]["subscriptions"]["alpha"]["product_plan_identifier"],
            json!("monthly")
        );
    }

    #[test]
    fn lists_non_subscriptions_oldest_first_with_original_purchase_fallback() {
        let mut state =
            CustomerState::new("u", d("2026-01-01T00:00:00Z"), d("2026-01-01T00:00:00Z"));
        let mut second = crate::types::NonSubscription::new(
            "n2",
            "coins",
            Store::AppStore,
            false,
            d("2026-01-05T00:00:00Z"),
            "t2",
        );
        second.price = Some(Price {
            amount: 2.0,
            currency: "USD".into(),
            tax: None,
        });
        let mut first = crate::types::NonSubscription::new(
            "n1",
            "coins",
            Store::AppStore,
            true,
            d("2026-01-02T00:00:00Z"),
            "t1",
        );
        first.original_purchase_date = Some(d("2026-01-01T00:00:00Z"));
        state.non_subscriptions.push(second);
        state.non_subscriptions.push(first);

        let info = build_customer_info(
            &state,
            &EntitlementMap::new(),
            d("2026-01-06T00:00:00Z"),
            CustomerInfoOptions::default(),
        );
        let value = serde_json::to_value(&info).unwrap();
        let coins = value["subscriber"]["non_subscriptions"]["coins"]
            .as_array()
            .unwrap();
        assert_eq!(coins.len(), 2);
        assert_eq!(coins[0]["id"], json!("n1"));
        assert_eq!(coins[0]["is_sandbox"], json!(true));
        assert_eq!(
            coins[0]["original_purchase_date"],
            json!("2026-01-01T00:00:00Z")
        );
        assert_eq!(coins[1]["id"], json!("n2"));
        // With no original date, the purchase date is used.
        assert_eq!(
            coins[1]["original_purchase_date"],
            json!("2026-01-05T00:00:00Z")
        );
    }

    #[test]
    fn includes_attributes_only_when_asked() {
        let mut state =
            CustomerState::new("u", d("2026-01-01T00:00:00Z"), d("2026-01-01T00:00:00Z"));
        state.attributes.insert(
            "$email".into(),
            AttributeValue {
                value: Some("a@b.c".into()),
                updated_at_ms: 1_767_225_600_000,
            },
        );
        let now = d("2026-01-01T00:00:00Z");
        let without = build_customer_info(
            &state,
            &EntitlementMap::new(),
            now,
            CustomerInfoOptions::default(),
        );
        assert!(
            serde_json::to_value(&without).unwrap()["subscriber"]
                .get("subscriber_attributes")
                .is_none()
        );
        let with = build_customer_info(
            &state,
            &EntitlementMap::new(),
            now,
            CustomerInfoOptions {
                include_attributes: true,
            },
        );
        let value = serde_json::to_value(&with).unwrap();
        assert_eq!(
            value["subscriber"]["subscriber_attributes"]["$email"],
            json!({ "value": "a@b.c", "updated_at_ms": 1_767_225_600_000_i64 })
        );
    }

    #[test]
    fn blocked_customers_have_no_entitlements_but_keep_their_purchases() {
        let mut state =
            CustomerState::new("u", d("2026-01-01T00:00:00Z"), d("2026-01-01T00:00:00Z"));
        state.subscriptions.push(subscription());
        state.access = Some(crate::types::Access {
            blocked: Some(true),
            sandbox: None,
        });
        let info = build_customer_info(
            &state,
            &catalog(),
            d("2026-01-15T00:00:00Z"),
            CustomerInfoOptions::default(),
        );
        let value = serde_json::to_value(&info).unwrap();
        assert_eq!(value["subscriber"]["entitlements"], json!({}));
        assert!(value["subscriber"]["subscriptions"]["pro"].is_object());
    }

    #[test]
    fn skips_the_plan_key_when_empty() {
        let mut state =
            CustomerState::new("u", d("2026-01-01T00:00:00Z"), d("2026-01-01T00:00:00Z"));
        let mut s = subscription();
        s.product_plan_identifier = Some(String::new());
        state.subscriptions.push(s);
        let value = serde_json::to_value(build_customer_info(
            &state,
            &catalog(),
            d("2026-01-15T00:00:00Z"),
            CustomerInfoOptions::default(),
        ))
        .unwrap();
        assert!(
            value["subscriber"]["subscriptions"]["pro"]
                .get("product_plan_identifier")
                .is_none()
        );
    }
}
