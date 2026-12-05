//! The RevenueCat API v2 objects the importer reads, ported from
//! `packages/importer/src/revenuecat.ts`, plus the target's import responses (which mirror them).
//!
//! Every timestamp is milliseconds since the epoch, as RevenueCat sends them. Fields the importer
//! does not use are ignored, and every optional field tolerates `null` or absence, so a new
//! RevenueCat field never breaks a migration.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// RevenueCat's API host. The importer's HTTP client lives outside this crate.
pub const RC_API: &str = "https://api.revenuecat.com";

/// A paginated list: `next_page` is the absolute URL of the following page.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RcList<T> {
    #[serde(default)]
    pub object: Option<String>,
    #[serde(default)]
    pub items: Vec<T>,
    #[serde(default)]
    pub next_page: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
}

impl<T> RcList<T> {
    pub fn new(items: Vec<T>) -> Self {
        Self {
            object: Some("list".into()),
            items,
            next_page: None,
            url: None,
        }
    }
}

impl<T> Default for RcList<T> {
    fn default() -> Self {
        Self {
            object: None,
            items: Vec::new(),
            next_page: None,
            url: None,
        }
    }
}

/* ---- apps ---- */

/// `app_store` and `mac_app_store` blocks.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AppStoreBlock {
    #[serde(default)]
    pub bundle_id: Option<String>,
    #[serde(default)]
    pub subscription_key_configured: Option<bool>,
    #[serde(default)]
    pub app_store_connect_api_key_configured: Option<bool>,
}

/// A `play_store` or `amazon` block (both name a package).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct StorePackageBlock {
    #[serde(default)]
    pub package_name: Option<String>,
    #[serde(default)]
    pub play_service_account_credentials_configured: Option<bool>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct StripeAppBlock {
    #[serde(default)]
    pub stripe_account_id: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PaddleAppBlock {
    #[serde(default)]
    pub paddle_is_sandbox: Option<bool>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RokuAppBlock {
    #[serde(default)]
    pub roku_channel_id: Option<String>,
    #[serde(default)]
    pub roku_channel_name: Option<String>,
}

/// An app. The store's own block is named after its type, so `type = "app_store"` reads
/// `app_store`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RcApp {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(rename = "type")]
    pub app_type: String,
    #[serde(default)]
    pub project_id: Option<String>,
    #[serde(default)]
    pub created_at: Option<i64>,
    #[serde(default)]
    pub app_store: Option<AppStoreBlock>,
    #[serde(default)]
    pub mac_app_store: Option<AppStoreBlock>,
    #[serde(default)]
    pub play_store: Option<StorePackageBlock>,
    #[serde(default)]
    pub amazon: Option<StorePackageBlock>,
    #[serde(default)]
    pub stripe: Option<StripeAppBlock>,
    #[serde(default)]
    pub paddle: Option<PaddleAppBlock>,
    #[serde(default)]
    pub roku: Option<RokuAppBlock>,
}

/// A public SDK key; the importer keeps the production one so shipped apps keep working.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RcPublicKey {
    pub id: String,
    pub key: String,
    #[serde(default)]
    pub environment: String,
    #[serde(default)]
    pub app_id: String,
}

/* ---- catalog ---- */

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RcSubscriptionInfo {
    #[serde(default)]
    pub duration: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RcOneTimeInfo {
    #[serde(default)]
    pub is_consumable: Option<bool>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RcProduct {
    pub id: String,
    #[serde(default)]
    pub store_identifier: String,
    #[serde(rename = "type", default)]
    pub product_type: String,
    #[serde(default)]
    pub state: Option<String>,
    #[serde(default)]
    pub display_name: Option<String>,
    #[serde(default)]
    pub app_id: String,
    #[serde(default)]
    pub subscription: Option<RcSubscriptionInfo>,
    #[serde(default)]
    pub one_time: Option<RcOneTimeInfo>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RcEntitlement {
    pub id: String,
    #[serde(default)]
    pub lookup_key: String,
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    pub state: Option<String>,
    #[serde(default)]
    pub product_ids: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RcOffering {
    pub id: String,
    #[serde(default)]
    pub lookup_key: String,
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    pub is_current: bool,
    #[serde(default)]
    pub state: Option<String>,
    #[serde(default)]
    pub metadata: Option<Value>,
    #[serde(default)]
    pub packages: Vec<RcPackage>,
}

/// A product attached to a package, with who may see it (`all`, `new`, …).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RcPackageProduct {
    pub product: RcProduct,
    #[serde(default)]
    pub eligibility_criteria: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RcPackage {
    pub id: String,
    #[serde(default)]
    pub lookup_key: String,
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    pub position: Option<i32>,
    #[serde(default)]
    pub products: Option<RcList<RcPackageProduct>>,
}

/* ---- customers ---- */

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RcActiveEntitlement {
    pub entitlement_id: String,
    #[serde(default)]
    pub expires_at: Option<i64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RcAttribute {
    pub name: String,
    #[serde(default)]
    pub value: Option<String>,
    #[serde(default)]
    pub updated_at: Option<i64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RcAlias {
    pub id: String,
    #[serde(default)]
    pub created_at: Option<i64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RcCustomer {
    pub id: String,
    #[serde(default)]
    pub first_seen_at: Option<i64>,
    #[serde(default)]
    pub last_seen_at: Option<i64>,
    #[serde(default)]
    pub last_seen_app_version: Option<String>,
    #[serde(default)]
    pub last_seen_country: Option<String>,
    #[serde(default)]
    pub last_seen_platform: Option<String>,
    #[serde(default)]
    pub active_entitlements: Option<RcList<RcActiveEntitlement>>,
    #[serde(default)]
    pub attributes: Option<RcList<RcAttribute>>,
}

/// Money as RevenueCat reports it: a currency and a gross amount, with optional commission, tax
/// and proceeds (micros are not used; the values are already in the currency's units).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RcMoney {
    #[serde(default)]
    pub currency: String,
    #[serde(default)]
    pub gross: f64,
    #[serde(default)]
    pub commission: Option<f64>,
    #[serde(default)]
    pub tax: Option<f64>,
    #[serde(default)]
    pub proceeds: Option<f64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RcTransaction {
    pub id: String,
    #[serde(default)]
    pub purchased_at: i64,
    #[serde(default)]
    pub product_store_identifier: String,
    #[serde(default)]
    pub revenue_in_local_currency: Option<RcMoney>,
    #[serde(default)]
    pub revenue_in_usd: Option<RcMoney>,
    #[serde(default)]
    pub expiration_date: Option<i64>,
    #[serde(default)]
    pub effective_expiration_date: Option<i64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RcSubscription {
    pub id: String,
    #[serde(default)]
    pub customer_id: String,
    #[serde(default)]
    pub product_id: Option<String>,
    #[serde(default)]
    pub starts_at: i64,
    #[serde(default)]
    pub current_period_starts_at: i64,
    #[serde(default)]
    pub current_period_ends_at: Option<i64>,
    #[serde(default)]
    pub ends_at: Option<i64>,
    #[serde(default)]
    pub gives_access: bool,
    #[serde(default)]
    pub pending_payment: Option<bool>,
    #[serde(default)]
    pub auto_renewal_status: Option<String>,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub total_revenue_in_usd: Option<RcMoney>,
    #[serde(default)]
    pub presented_offering_id: Option<String>,
    #[serde(default)]
    pub entitlements: Option<RcList<RcEntitlement>>,
    /// `production` or `sandbox`.
    #[serde(default)]
    pub environment: String,
    #[serde(default)]
    pub store: String,
    #[serde(default)]
    pub store_subscription_identifier: String,
    /// `purchased` or `family_shared`.
    #[serde(default)]
    pub ownership: Option<String>,
    #[serde(default)]
    pub country: Option<String>,
    /// Fetched separately (`GET /subscriptions/{id}/transactions`); inline when a snapshot carries them.
    #[serde(default)]
    pub transactions: Vec<RcTransaction>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RcPurchase {
    pub id: String,
    #[serde(default)]
    pub customer_id: String,
    #[serde(default)]
    pub product_id: String,
    #[serde(default)]
    pub purchased_at: i64,
    #[serde(default)]
    pub revenue_in_usd: Option<RcMoney>,
    #[serde(default)]
    pub quantity: Option<i64>,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub environment: String,
    #[serde(default)]
    pub store: String,
    #[serde(default)]
    pub store_purchase_identifier: String,
    #[serde(default)]
    pub ownership: Option<String>,
    #[serde(default)]
    pub country: Option<String>,
    #[serde(default)]
    pub entitlements: Option<RcList<RcEntitlement>>,
}

/* ---- the target's import responses ---- */

/// A FullRevenue entitlement (the same shape as RevenueCat's, with its attached products).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FrEntitlement {
    pub id: String,
    #[serde(default)]
    pub lookup_key: String,
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    pub state: Option<String>,
    #[serde(default)]
    pub products: RcList<RcProduct>,
}

/// A FullRevenue offering with its packages.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FrOffering {
    pub id: String,
    #[serde(default)]
    pub lookup_key: String,
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    pub is_current: bool,
    #[serde(default)]
    pub state: Option<String>,
    #[serde(default)]
    pub metadata: Option<Value>,
    #[serde(default)]
    pub packages: RcList<RcPackage>,
}

/// One customer of `POST /v2/projects/{id}/import/customers`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ImportResultCustomer {
    pub id: String,
    /// `created`, `updated` or `merged`.
    pub status: String,
    #[serde(default)]
    pub subscriptions: u64,
    #[serde(default)]
    pub purchases: u64,
    #[serde(default)]
    pub needs_token_refresh: u64,
    #[serde(default)]
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ImportResult {
    #[serde(default)]
    pub customers: Vec<ImportResultCustomer>,
}

/// `GET /v2/projects/{id}/import/status`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ImportStatus {
    #[serde(default)]
    pub customers: u64,
    #[serde(default)]
    pub subscriptions: u64,
    #[serde(default)]
    pub needs_token_refresh: u64,
    #[serde(default)]
    pub needs_token_refresh_by_app: std::collections::BTreeMap<String, u64>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_app_reads_its_store_block() {
        let app: RcApp = serde_json::from_str(
            r#"{"object":"app","id":"appa_ios","name":"Scanner iOS","type":"app_store","project_id":"proj",
                "app_store":{"bundle_id":"com.example.scanner","subscription_key_configured":true},"unknown":1}"#,
        )
        .unwrap();
        assert_eq!(
            app.app_store.as_ref().unwrap().bundle_id.as_deref(),
            Some("com.example.scanner")
        );
        assert_eq!(
            app.app_store.as_ref().unwrap().subscription_key_configured,
            Some(true)
        );
        let play: RcApp = serde_json::from_str(
            r#"{"id":"a","name":"Android","type":"play_store","play_store":{"package_name":"com.example","play_service_account_credentials_configured":true}}"#,
        )
        .unwrap();
        assert_eq!(
            play.play_store.unwrap().package_name.as_deref(),
            Some("com.example")
        );
    }

    #[test]
    fn lists_and_pages_read_as_revenuecat_sends_them() {
        let page: RcList<RcProduct> = serde_json::from_str(
            r#"{"object":"list","items":[{"id":"prod_1","store_identifier":"pro_monthly","type":"subscription","app_id":"a",
                "subscription":{"duration":"P1M"}}],"next_page":"https://api.revenuecat.com/v2/projects/p/products?starting_after=x"}"#,
        )
        .unwrap();
        assert_eq!(
            page.items[0]
                .subscription
                .as_ref()
                .unwrap()
                .duration
                .as_deref(),
            Some("P1M")
        );
        assert!(page.next_page.is_some());
        assert!(RcList::<RcProduct>::new(vec![]).items.is_empty());
    }

    #[test]
    fn a_subscription_carries_transactions_and_money() {
        let sub: RcSubscription = serde_json::from_str(
            r#"{"id":"sub1","customer_id":"u","product_id":"p","starts_at":1,"current_period_starts_at":2,
                "current_period_ends_at":3,"gives_access":true,"auto_renewal_status":"will_renew","status":"active",
                "store":"app_store","environment":"production","store_subscription_identifier":"t3",
                "entitlements":{"object":"list","items":[{"id":"entl_pro","lookup_key":"pro"}]},
                "transactions":[{"id":"t1","purchased_at":10,"revenue_in_local_currency":{"currency":"EUR","gross":8.99}}]}"#,
        )
        .unwrap();
        assert_eq!(
            sub.transactions[0]
                .revenue_in_local_currency
                .as_ref()
                .unwrap()
                .gross,
            8.99
        );
        assert_eq!(sub.entitlements.unwrap().items[0].lookup_key, "pro");
        assert_eq!(sub.ownership, None);
    }

    #[test]
    fn optional_fields_tolerate_null_and_absence() {
        let customer: RcCustomer =
            serde_json::from_str(r#"{"id":"u","first_seen_at":1,"last_seen_at":null}"#).unwrap();
        assert_eq!(customer.last_seen_at, None);
        assert!(customer.active_entitlements.is_none());
        let money: RcMoney = serde_json::from_str(r#"{"currency":"USD","gross":9.99}"#).unwrap();
        assert_eq!(money.proceeds, None);
        let status: ImportStatus =
            serde_json::from_str(r#"{"customers":3,"needs_token_refresh":1}"#).unwrap();
        assert_eq!(status.customers, 3);
    }
}
