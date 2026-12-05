//! The domain model: stores, prices, subscriptions, customers and entitlements.
//!
//! These structs are the in-memory shape the TypeScript core passes around (`types.ts`). They are not
//! a wire shape by themselves: the SDK decoders read the JSON built in [`crate::customer_info`], and
//! `undefined` and `null` are collapsed to `None` here because every consumer in the TypeScript core
//! treats them the same (`??`, truthiness). When a type is serialized, its wire format is the one its
//! TypeScript producer writes, never a blanket derive.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};

use crate::wire_str::wire_str_enum;

wire_str_enum! {
    /// Stores a purchase can come from. Values are the wire strings the SDKs decode.
    pub enum Store {
        AppStore => "app_store",
        MacAppStore => "mac_app_store",
        PlayStore => "play_store",
        Amazon => "amazon",
        Stripe => "stripe",
        RcBilling => "rc_billing",
        Promotional => "promotional",
        External => "external",
        Paddle => "paddle",
        TestStore => "test_store",
        Roku => "roku",
        Galaxy => "galaxy",
    }
}

wire_str_enum! {
    /// The kind of period a subscription is in.
    pub enum PeriodType {
        Normal => "normal",
        Trial => "trial",
        Intro => "intro",
        Promotional => "promotional",
        Prepaid => "prepaid",
    }
}

wire_str_enum! {
    /// Ownership as customer info reports it.
    pub enum OwnershipType {
        Purchased => "PURCHASED",
        FamilyShared => "FAMILY_SHARED",
    }
}

wire_str_enum! {
    /// Whether the purchase came from production or a sandbox.
    pub enum Environment {
        Production => "production",
        Sandbox => "sandbox",
    }
}

wire_str_enum! {
    /// The kind of store offer a period was bought with (the charts' "Offer type" values).
    pub enum OfferType {
        FreeTrial => "free_trial",
        Introductory => "introductory",
        Promotional => "promotional",
        OfferCode => "offer_code",
        WinBack => "win_back",
        Unspecified => "unspecified",
    }
}

wire_str_enum! {
    /// `cancel_reason` carried by a subscription, as the store reported it.
    pub enum SubscriptionCancelReason {
        PriceIncrease => "PRICE_INCREASE",
        DeveloperInitiated => "DEVELOPER_INITIATED",
        BillingError => "BILLING_ERROR",
    }
}

wire_str_enum! {
    /// An outstanding price increase: consent required but not given yet, or accepted.
    pub enum PriceIncreaseStatus {
        Pending => "pending",
        Accepted => "accepted",
    }
}

/// An amount and its currency, with any tax the store reported inside it.
#[derive(Debug, Clone, PartialEq, Default, serde::Serialize, serde::Deserialize)]
pub struct Price {
    pub amount: f64,
    pub currency: String,
    /// Tax inside `amount` (same currency), when the store reported it (Stripe, Paddle, Google orders).
    /// `None` covers both `undefined` and `null`, which `tax.ts` treats identically.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tax: Option<f64>,
}

/// One subscription chain as the server knows it.
#[derive(Debug, Clone, PartialEq)]
pub struct Subscription {
    pub product_identifier: String,
    /// Google base plan id, when the product is `subscriptionId:basePlanId`.
    pub product_plan_identifier: Option<String>,
    pub store: Store,
    pub is_sandbox: bool,
    pub purchase_date: DateTime<Utc>,
    pub original_purchase_date: DateTime<Utc>,
    /// `None` only for promotional lifetime grants.
    pub expires_date: Option<DateTime<Utc>>,
    pub period_type: PeriodType,
    pub ownership_type: Option<OwnershipType>,
    pub unsubscribe_detected_at: Option<DateTime<Utc>>,
    pub billing_issues_detected_at: Option<DateTime<Utc>>,
    pub grace_period_expires_date: Option<DateTime<Utc>>,
    pub refunded_at: Option<DateTime<Utc>>,
    pub auto_resume_date: Option<DateTime<Utc>>,
    pub store_transaction_id: Option<String>,
    pub original_transaction_id: Option<String>,
    pub price: Option<Price>,
    pub display_name: Option<String>,
    pub management_url: Option<String>,
    /// Promotional grants carry the entitlement they unlock.
    pub entitlement_identifier: Option<String>,
    /// The product the next period renews into while a downgrade or crossgrade is scheduled.
    pub auto_renew_product_id: Option<String>,
    /// Why auto-renew is off when it is more than the customer turning it off.
    pub cancel_reason: Option<SubscriptionCancelReason>,
    /// An outstanding price increase.
    pub price_increase_status: Option<PriceIncreaseStatus>,
}

impl Subscription {
    /// A subscription with every optional field unset; adapters fill in what the store reported.
    pub fn new(
        product_identifier: impl Into<String>,
        store: Store,
        purchase_date: DateTime<Utc>,
        original_purchase_date: DateTime<Utc>,
        expires_date: Option<DateTime<Utc>>,
        period_type: PeriodType,
    ) -> Self {
        Self {
            product_identifier: product_identifier.into(),
            product_plan_identifier: None,
            store,
            is_sandbox: false,
            purchase_date,
            original_purchase_date,
            expires_date,
            period_type,
            ownership_type: None,
            unsubscribe_detected_at: None,
            billing_issues_detected_at: None,
            grace_period_expires_date: None,
            refunded_at: None,
            auto_resume_date: None,
            store_transaction_id: None,
            original_transaction_id: None,
            price: None,
            display_name: None,
            management_url: None,
            entitlement_identifier: None,
            auto_renew_product_id: None,
            cancel_reason: None,
            price_increase_status: None,
        }
    }
}

/// A one-time purchase: consumable, non-consumable or non-renewing subscription.
#[derive(Debug, Clone, PartialEq)]
pub struct NonSubscription {
    pub id: String,
    pub product_identifier: String,
    pub store: Store,
    pub is_sandbox: bool,
    pub purchase_date: DateTime<Utc>,
    pub original_purchase_date: Option<DateTime<Utc>>,
    pub store_transaction_id: String,
    pub price: Option<Price>,
    pub display_name: Option<String>,
    /// Consumables are finished by the SDK; non-consumables grant lifetime access.
    pub is_consumable: Option<bool>,
    pub refunded_at: Option<DateTime<Utc>>,
}

impl NonSubscription {
    /// A one-time purchase with every optional field unset.
    pub fn new(
        id: impl Into<String>,
        product_identifier: impl Into<String>,
        store: Store,
        is_sandbox: bool,
        purchase_date: DateTime<Utc>,
        store_transaction_id: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            product_identifier: product_identifier.into(),
            store,
            is_sandbox,
            purchase_date,
            original_purchase_date: None,
            store_transaction_id: store_transaction_id.into(),
            price: None,
            display_name: None,
            is_consumable: None,
            refunded_at: None,
        }
    }
}

/// A subscriber attribute and when it was last set (epoch milliseconds).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttributeValue {
    pub value: Option<String>,
    pub updated_at_ms: i64,
}

/// Project rules that take access away. Absent means full access.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Access {
    /// One of the customer's app user ids is on the block list: grants nothing.
    pub blocked: Option<bool>,
    /// `Some(false)`: sandbox testing access does not include this customer.
    pub sandbox: Option<bool>,
}

/// Everything needed to answer "who is this customer and what do they have?".
#[derive(Debug, Clone, PartialEq)]
pub struct CustomerState {
    pub original_app_user_id: String,
    pub first_seen: DateTime<Utc>,
    pub last_seen: DateTime<Utc>,
    pub original_application_version: Option<String>,
    pub original_purchase_date: Option<DateTime<Utc>>,
    pub management_url: Option<String>,
    pub subscriptions: Vec<Subscription>,
    pub non_subscriptions: Vec<NonSubscription>,
    pub attributes: BTreeMap<String, AttributeValue>,
    pub access: Option<Access>,
}

impl CustomerState {
    /// A customer with no purchases and no attributes.
    pub fn new(
        original_app_user_id: impl Into<String>,
        first_seen: DateTime<Utc>,
        last_seen: DateTime<Utc>,
    ) -> Self {
        Self {
            original_app_user_id: original_app_user_id.into(),
            first_seen,
            last_seen,
            original_application_version: None,
            original_purchase_date: None,
            management_url: None,
            subscriptions: Vec::new(),
            non_subscriptions: Vec::new(),
            attributes: BTreeMap::new(),
            access: None,
        }
    }
}

/// Entitlement lookup key -> product identifiers that unlock it (project catalog).
pub type EntitlementMap = BTreeMap<String, Vec<String>>;

/// An entitlement the catalog maps to at least one purchase the customer has.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveEntitlement {
    pub identifier: String,
    pub product_identifier: String,
    pub product_plan_identifier: Option<String>,
    pub purchase_date: DateTime<Utc>,
    /// `None` = lifetime. During a grace period this is the grace end, so the SDK keeps access.
    pub expires_date: Option<DateTime<Utc>>,
    pub grace_period_expires_date: Option<DateTime<Utc>>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn store_wire_strings_match_the_typescript_union() {
        let expected = [
            "app_store",
            "mac_app_store",
            "play_store",
            "amazon",
            "stripe",
            "rc_billing",
            "promotional",
            "external",
            "paddle",
            "test_store",
            "roku",
            "galaxy",
        ];
        let actual: Vec<&str> = Store::ALL.iter().map(|s| s.as_str()).collect();
        assert_eq!(actual, expected);
        for store in Store::ALL {
            assert_eq!(
                serde_json::to_string(store).unwrap(),
                format!("\"{}\"", store)
            );
            assert_eq!(store.as_str().parse::<Store>().unwrap(), *store);
        }
    }

    #[test]
    fn other_enums_match_their_typescript_unions() {
        assert_eq!(
            PeriodType::ALL
                .iter()
                .map(|p| p.as_str())
                .collect::<Vec<_>>(),
            ["normal", "trial", "intro", "promotional", "prepaid"]
        );
        assert_eq!(OwnershipType::Purchased.as_str(), "PURCHASED");
        assert_eq!(OwnershipType::FamilyShared.as_str(), "FAMILY_SHARED");
        assert_eq!(Environment::Sandbox.as_str(), "sandbox");
        assert_eq!(OfferType::WinBack.as_str(), "win_back");
        assert_eq!(
            SubscriptionCancelReason::DeveloperInitiated.as_str(),
            "DEVELOPER_INITIATED"
        );
        assert_eq!(PriceIncreaseStatus::Pending.as_str(), "pending");
    }

    #[test]
    fn price_omits_unknown_tax_but_keeps_a_reported_zero() {
        let without = Price {
            amount: 9.99,
            currency: "USD".into(),
            tax: None,
        };
        assert_eq!(
            serde_json::to_value(&without).unwrap(),
            serde_json::json!({ "amount": 9.99, "currency": "USD" })
        );
        let zero = Price {
            tax: Some(0.0),
            ..without
        };
        assert_eq!(
            serde_json::to_value(&zero).unwrap(),
            serde_json::json!({ "amount": 9.99, "currency": "USD", "tax": 0.0 })
        );
    }
}
