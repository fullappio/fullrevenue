//! StoreKit 2 signed transactions and renewal info → the verified purchase the pipeline stores.
//!
//! Ported from `apps/server/src/stores/apple/map.ts`. The mapping is a pure function of the Apple
//! payload, the renewal info and the clock the caller passes: no I/O, no database, no global state.
//! What the snapshot cannot say — whether this period is new, what the stored chain knew — is left
//! to the notification decisions in [`crate::apple::notifications`] and to the adapter.
//!
//! Apple dates are epoch milliseconds and prices are milliunits (thousandths of the storefront
//! currency), like RevenueCat's wire vocabulary. Unknown JSON fields are ignored, so a new Apple
//! field never fails a purchase.

use chrono::{DateTime, Utc};
use fr_core::{
    OfferType, OwnershipType, PeriodType, Price, PriceIncreaseStatus, Store, Subscription,
    SubscriptionCancelReason,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The `type` of an auto-renewable subscription transaction; every other value is a one-time
/// purchase.
pub const AUTO_RENEWABLE: &str = "Auto-Renewable Subscription";

/// The `type` of a consumable transaction.
pub const CONSUMABLE: &str = "Consumable";

/// The environment Apple names for App Store traffic. Everything else (`Sandbox`, `Xcode`,
/// `LocalTesting`, an empty value) is not production.
pub const PRODUCTION: &str = "Production";

/// `JWSTransactionDecodedPayload` (the fields this server reads), decoded from a signed
/// transaction. Dates are epoch milliseconds, `price` is milliunits.
///
/// Missing fields stay `None` so a payload Apple adds to never fails: [`AppleTransaction::normalized`]
/// checks the fields every mapping needs and fills the two Apple omits.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AppleTransaction {
    pub transaction_id: Option<String>,
    pub original_transaction_id: Option<String>,
    pub bundle_id: Option<String>,
    pub product_id: Option<String>,
    pub purchase_date: Option<i64>,
    pub original_purchase_date: Option<i64>,
    pub expires_date: Option<i64>,
    /// `Auto-Renewable Subscription`, `Non-Consumable`, `Consumable` or `Non-Renewing Subscription`.
    #[serde(rename = "type")]
    pub kind: Option<String>,
    pub in_app_ownership_type: Option<String>,
    pub app_account_token: Option<String>,
    pub revocation_date: Option<i64>,
    pub revocation_reason: Option<i64>,
    pub is_upgraded: Option<bool>,
    /// Apple's `offerType`: 1 introductory, 2 promotional, 3 offer code, 4 win-back.
    pub offer_type: Option<i64>,
    /// The promotional offer, offer code or win-back identifier (none for introductory offers).
    pub offer_identifier: Option<String>,
    /// `FREE_TRIAL`, `PAY_AS_YOU_GO`, `PAY_UP_FRONT` or a value Apple adds later.
    pub offer_discount_type: Option<String>,
    pub environment: Option<String>,
    /// ISO 3166-1 alpha-3 storefront.
    pub storefront: Option<String>,
    /// Milliunits of `currency`.
    pub price: Option<i64>,
    pub currency: Option<String>,
    pub signed_date: Option<i64>,
    /// Present only for Advanced Commerce API SKUs; picks Send Consumption Information V1.
    pub advanced_commerce_info: Option<Value>,
    /// App Store Server API 1.21: `MONTHLY` for a monthly plan with a 12-month commitment (iOS 26.4).
    pub billing_plan_type: Option<String>,
}

impl AppleTransaction {
    /// Checks the fields every transaction carries and fills the ones Apple omits, like
    /// `verifyTransactionJws` in the TypeScript adapter: `originalTransactionId` defaults to
    /// `transactionId`, `originalPurchaseDate` to `purchaseDate`.
    pub fn normalized(mut self) -> Result<Self, MapError> {
        self.normalize()?;
        Ok(self)
    }

    fn normalize(&mut self) -> Result<(), MapError> {
        let Some(transaction_id) = self
            .transaction_id
            .as_deref()
            .filter(|id| !id.is_empty())
            .map(str::to_owned)
        else {
            return Err(MapError::NotATransaction);
        };
        if self
            .product_id
            .as_deref()
            .is_none_or(|product| product.is_empty())
        {
            return Err(MapError::NotATransaction);
        }
        if self.purchase_date.is_none() {
            return Err(MapError::NotATransaction);
        }
        if self
            .original_transaction_id
            .as_deref()
            .unwrap_or("")
            .is_empty()
        {
            self.original_transaction_id = Some(transaction_id);
        }
        if self.original_purchase_date.unwrap_or(0) == 0 {
            self.original_purchase_date = self.purchase_date;
        }
        Ok(())
    }

    /// `transactionId` when the payload was normalized.
    pub fn transaction_id(&self) -> &str {
        self.transaction_id.as_deref().unwrap_or("")
    }

    /// The chain's first transaction id, falling back to `transactionId` before normalization.
    pub fn original_transaction_id(&self) -> &str {
        self.original_transaction_id
            .as_deref()
            .filter(|id| !id.is_empty())
            .or(self.transaction_id.as_deref())
            .unwrap_or("")
    }

    /// `productId` when present.
    pub fn product_id(&self) -> &str {
        self.product_id.as_deref().unwrap_or("")
    }

    pub fn purchase_date_ms(&self) -> i64 {
        self.purchase_date.unwrap_or(0)
    }

    /// Whether this is an auto-renewable subscription.
    pub fn is_subscription(&self) -> bool {
        self.kind.as_deref() == Some(AUTO_RENEWABLE)
    }

    /// Whether this is a consumable (the SDK finishes it) rather than a durable purchase.
    pub fn is_consumable(&self) -> bool {
        self.kind.as_deref() == Some(CONSUMABLE)
    }

    /// True for a sandbox (or Xcode/local testing) transaction. A payload without an environment
    /// is not production, so it is sandbox, like `tx.environment !== "Production"`.
    pub fn is_sandbox(&self) -> bool {
        self.environment.as_deref() != Some(PRODUCTION)
    }

    /// The store's offer for this period, and its identifier.
    pub fn offer(&self) -> Offer {
        offer_of(
            self.offer_type,
            self.offer_identifier.as_deref(),
            self.offer_discount_type.as_deref(),
            self.price,
        )
    }

    /// The RevenueCat period type of this transaction.
    pub fn period_type(&self) -> PeriodType {
        period_type_of(
            self.offer_type,
            self.offer_discount_type.as_deref(),
            self.price,
        )
    }

    /// `monthly` for Apple's `MONTHLY` billing plan (iOS 26.4's monthly plan with a 12-month
    /// commitment), otherwise none. The iOS SDK files offline entitlements under `product:monthly`.
    pub fn billing_plan(&self) -> Option<String> {
        billing_plan_of(self.billing_plan_type.as_deref())
    }

    /// The price Apple reported, when it named both an amount and a currency.
    pub fn price(&self) -> Option<Price> {
        price_of(self.price, self.currency.as_deref())
    }

    /// The country in RevenueCat's alpha-2 form, from the App Store storefront.
    pub fn country_code(&self) -> Option<String> {
        alpha2(self.storefront.as_deref())
    }

    /// True when the SKU was sold through the Advanced Commerce API, which only Send Consumption
    /// Information V1 accepts (`services/refunds.ts`).
    pub fn has_advanced_commerce_info(&self) -> bool {
        self.advanced_commerce_info.is_some()
    }
}

/// `JWSRenewalInfoDecodedPayload` (the fields this server reads).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AppleRenewalInfo {
    pub original_transaction_id: Option<String>,
    pub product_id: Option<String>,
    pub auto_renew_product_id: Option<String>,
    /// 1 = auto-renew on, 0 = the customer turned it off.
    pub auto_renew_status: Option<i64>,
    pub is_in_billing_retry_period: Option<bool>,
    pub grace_period_expires_date: Option<i64>,
    /// 1 customer cancelled, 2 billing error, 3 declined a price increase, 4 product unavailable,
    /// 5 other.
    pub expiration_intent: Option<i64>,
    /// 0 = the customer has not answered an outstanding price increase, 1 = consented (or no
    /// consent was needed).
    pub price_increase_status: Option<i64>,
    pub renewal_price: Option<i64>,
    pub currency: Option<String>,
    pub signed_date: Option<i64>,
    /// Win-back offers the customer may redeem now, best first (App Store Server API 1.12+).
    pub eligible_win_back_offer_ids: Option<Value>,
    /// The billing plan of the next period (App Store Server API 1.21).
    pub renewal_billing_plan_type: Option<String>,
}

impl AppleRenewalInfo {
    /// The win-back offer ids, when Apple listed one; a non-array value is no offer, like
    /// `Array.isArray` in the TypeScript.
    pub fn win_back_offer_ids(&self) -> Vec<String> {
        self.eligible_win_back_offer_ids
            .as_ref()
            .and_then(Value::as_array)
            .map(|ids| {
                ids.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Whether Apple says a payment failed and it is retrying.
    pub fn billing_retry(&self) -> bool {
        self.is_in_billing_retry_period == Some(true) || self.expiration_intent == Some(2)
    }

    /// The consent state of an outstanding price increase; `None` when Apple reports none.
    pub fn price_increase(&self) -> Option<PriceIncreaseStatus> {
        match self.price_increase_status {
            Some(0) => Some(PriceIncreaseStatus::Pending),
            Some(1) => Some(PriceIncreaseStatus::Accepted),
            _ => None,
        }
    }

    /// Why the subscription ended, when Apple says more than "the customer turned renew off".
    pub fn cancel_reason(&self) -> Option<SubscriptionCancelReason> {
        (self.expiration_intent == Some(3)).then_some(SubscriptionCancelReason::PriceIncrease)
    }
}

/// The offer of one period: its type and the store's offer id (both absent with no offer).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Offer {
    pub offer_type: Option<OfferType>,
    pub offer_id: Option<String>,
}

/// A field a store may leave out: keep the stored value (`Unstated`), clear it (`Absent`), or
/// replace it (`Present`). Maps the TypeScript's `undefined` versus `null` in the renewal mapping.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Reported<T> {
    /// Not reported: keep the stored value.
    #[default]
    Unstated,
    /// Reported as absent: clear the stored value.
    Absent,
    /// Reported with a value.
    Present(T),
}

impl<T> Reported<T> {
    pub fn present(&self) -> Option<&T> {
        match self {
            Self::Present(value) => Some(value),
            Self::Unstated | Self::Absent => None,
        }
    }

    /// The value for a shape that only has `Option` (the core `Subscription`).
    pub fn into_option(self) -> Option<T> {
        match self {
            Self::Present(value) => Some(value),
            Self::Unstated | Self::Absent => None,
        }
    }

    pub fn is_unstated(&self) -> bool {
        matches!(self, Self::Unstated)
    }
}

/// What a verified purchase is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PurchaseKind {
    Subscription,
    NonSubscription,
}

impl PurchaseKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Subscription => "subscription",
            Self::NonSubscription => "non_subscription",
        }
    }
}

impl std::fmt::Display for PurchaseKind {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// `VerifiedSubscription` (`stores/types.ts`), the fields the App Store sets.
#[derive(Debug, Clone, PartialEq)]
pub struct VerifiedSubscription {
    pub store: Store,
    /// The chain: Apple's `originalTransactionId`.
    pub store_key: String,
    pub product_identifier: String,
    /// `monthly` for the iOS 26.4 monthly billing plan.
    pub product_plan_identifier: Option<String>,
    pub is_sandbox: bool,
    pub purchase_date: DateTime<Utc>,
    pub original_purchase_date: DateTime<Utc>,
    pub expires_date: Option<DateTime<Utc>>,
    pub period_type: PeriodType,
    pub ownership_type: OwnershipType,
    pub unsubscribe_detected_at: Option<DateTime<Utc>>,
    pub billing_issues_detected_at: Option<DateTime<Utc>>,
    pub grace_period_expires_date: Option<DateTime<Utc>>,
    pub refunded_at: Option<DateTime<Utc>>,
    pub store_transaction_id: String,
    pub original_transaction_id: String,
    pub price: Option<Price>,
    pub country_code: Option<String>,
    /// The product the next period renews into after a downgrade or crossgrade.
    pub auto_renew_product_id: Option<String>,
    /// An outstanding price increase; `Unstated` means Apple said nothing (keep the stored value).
    pub price_increase_status: Reported<PriceIncreaseStatus>,
    /// Why the subscription ended beyond the customer turning renew off; `Unstated` keeps the
    /// stored value.
    pub cancel_reason: Reported<SubscriptionCancelReason>,
    /// The offer this period was bought with, and the store's offer id.
    pub offer_type: Option<OfferType>,
    pub offer_id: Option<String>,
    /// Win-back offers Apple says the customer may redeem. `Unstated` means no renewal info was
    /// read now (keep the stored value).
    pub eligible_win_back_offer_ids: Reported<Vec<String>>,
    /// The customer an SDK purchase was attributed to (`appAccountToken`).
    pub app_account_token: Option<String>,
    /// 0 customer-initiated, 1 other (`revocationReason`).
    pub revocation_reason: Option<i64>,
    /// The chain an immediate upgrade, downgrade or crossgrade replaced (`replacesStoreKey`): a
    /// Google Play `linkedPurchaseToken`, or the receipt an Amazon `SUBSCRIPTION_MODIFIED_IMMEDIATE`
    /// cancelled. Applying this purchase ends that chain with PRODUCT_CHANGE. The App Store never
    /// sets it: an Apple upgrade stays on the same `originalTransactionId`, so the product switch is
    /// derived on the chain itself.
    pub replaces_store_key: Option<String>,
    /// When the store says the replaced chain ended (`replacedExpiresDate`), if known.
    pub replaced_expires_date: Option<DateTime<Utc>>,
    /// When a paused subscription resumes (`autoResumeDate`: Google Play's pause, Paddle's
    /// scheduled resume). A pause first seen derives SUBSCRIPTION_PAUSED.
    pub auto_resume_date: Option<DateTime<Utc>>,
    /// Apple: every transaction id the store proved for this chain (`chainTransactionIds`), so a
    /// chain imported under another of its ids is adopted.
    pub chain_transaction_ids: Vec<String>,
    /// Google: the order ids Google reports for the replaced token (`replacedOrderIds`).
    pub replaced_order_ids: Vec<String>,
    /// The source states neither the billing plan nor the offer (`undefined` in the TypeScript: an
    /// unsigned StoreKit 1 receipt, a promotional grant): the stored ones are kept.
    pub plan_and_offer_unstated: bool,
}

impl VerifiedSubscription {
    pub fn kind(&self) -> PurchaseKind {
        PurchaseKind::Subscription
    }

    /// The core subscription row this purchase becomes. Fields the App Store does not report
    /// (display name, management URL, promotional entitlement) stay empty and are filled by the
    /// catalog and the adapter.
    pub fn to_subscription(&self) -> Subscription {
        Subscription {
            product_identifier: self.product_identifier.clone(),
            product_plan_identifier: self.product_plan_identifier.clone(),
            store: self.store,
            is_sandbox: self.is_sandbox,
            purchase_date: self.purchase_date,
            original_purchase_date: self.original_purchase_date,
            expires_date: self.expires_date,
            period_type: self.period_type,
            ownership_type: Some(self.ownership_type),
            unsubscribe_detected_at: self.unsubscribe_detected_at,
            billing_issues_detected_at: self.billing_issues_detected_at,
            grace_period_expires_date: self.grace_period_expires_date,
            refunded_at: self.refunded_at,
            auto_resume_date: self.auto_resume_date,
            store_transaction_id: Some(self.store_transaction_id.clone()),
            original_transaction_id: Some(self.original_transaction_id.clone()),
            price: self.price.clone(),
            display_name: None,
            management_url: None,
            entitlement_identifier: None,
            auto_renew_product_id: self.auto_renew_product_id.clone(),
            cancel_reason: self.cancel_reason.clone().into_option(),
            price_increase_status: self.price_increase_status.clone().into_option(),
        }
    }
}

/// `VerifiedOneTime`: a consumable, non-consumable or non-renewing subscription.
#[derive(Debug, Clone, PartialEq)]
pub struct VerifiedOneTime {
    pub store: Store,
    pub product_identifier: String,
    pub store_transaction_id: String,
    pub is_sandbox: bool,
    pub is_consumable: bool,
    pub purchase_date: DateTime<Utc>,
    pub refunded_at: Option<DateTime<Utc>>,
    pub price: Option<Price>,
    pub country_code: Option<String>,
    pub app_account_token: Option<String>,
    pub revocation_reason: Option<i64>,
}

impl VerifiedOneTime {
    pub fn kind(&self) -> PurchaseKind {
        PurchaseKind::NonSubscription
    }
}

/// `VerifiedPurchase`: a subscription chain or a one-time purchase.
// A subscription is much larger than a one-time purchase, but both are short-lived values returned
// once per verification (never kept in a large collection), so the enum stays unboxed.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq)]
pub enum VerifiedPurchase {
    Subscription(VerifiedSubscription),
    NonSubscription(VerifiedOneTime),
}

impl VerifiedPurchase {
    pub fn kind(&self) -> PurchaseKind {
        match self {
            Self::Subscription(purchase) => purchase.kind(),
            Self::NonSubscription(purchase) => purchase.kind(),
        }
    }

    pub fn store_transaction_id(&self) -> &str {
        match self {
            Self::Subscription(purchase) => &purchase.store_transaction_id,
            Self::NonSubscription(purchase) => &purchase.store_transaction_id,
        }
    }

    pub fn is_sandbox(&self) -> bool {
        match self {
            Self::Subscription(purchase) => purchase.is_sandbox,
            Self::NonSubscription(purchase) => purchase.is_sandbox,
        }
    }

    pub fn app_account_token(&self) -> Option<&str> {
        match self {
            Self::Subscription(purchase) => purchase.app_account_token.as_deref(),
            Self::NonSubscription(purchase) => purchase.app_account_token.as_deref(),
        }
    }

    pub fn as_subscription(&self) -> Option<&VerifiedSubscription> {
        match self {
            Self::Subscription(purchase) => Some(purchase),
            Self::NonSubscription(_) => None,
        }
    }
}

/// Detection times already stored for a chain, kept so re-applying the same state does not move
/// them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PreviousDetection {
    pub unsubscribe_detected_at: Option<DateTime<Utc>>,
    pub billing_issues_detected_at: Option<DateTime<Utc>>,
}

/// What the notification type tells us when the renewal info is missing or lags behind.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MapOverrides {
    pub auto_renew: Option<bool>,
    pub billing_issue: Option<bool>,
    pub price_increase: Option<PriceIncreaseStatus>,
    /// Only `PRICE_INCREASE` in practice: the customer declined the increase.
    pub cancel_reason: Option<SubscriptionCancelReason>,
}

/// The inputs every mapping needs.
#[derive(Clone, Debug, PartialEq)]
pub struct MapOptions<'a> {
    pub store: Store,
    pub renewal: Option<&'a AppleRenewalInfo>,
    /// When Apple's data says nothing, the moment the change was learned (notification signedDate
    /// or now).
    pub detected_at: DateTime<Utc>,
    pub previous: Option<PreviousDetection>,
    /// Overrides from the notification type when the renewal info is missing or lags.
    pub overrides: MapOverrides,
}

/// Why an Apple payload cannot be mapped.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum MapError {
    /// The JWS verified but is not an App Store transaction.
    #[error("The JWS is not an App Store transaction.")]
    NotATransaction,
    /// An epoch millisecond value outside `DateTime`'s range.
    #[error("The App Store transaction has an invalid date: {0}")]
    InvalidDate(i64),
}

/// The timestamp of an Apple epoch-millisecond value.
pub fn date_ms(millis: i64) -> Result<DateTime<Utc>, MapError> {
    DateTime::from_timestamp_millis(millis).ok_or(MapError::InvalidDate(millis))
}

fn optional_date_ms(millis: Option<i64>) -> Result<Option<DateTime<Utc>>, MapError> {
    millis.map(date_ms).transpose()
}

/// Period type in RevenueCat's vocabulary. Free offers are TRIAL; paid introductory offers and paid
/// offer codes are INTRO; paid promotional and win-back offers report NORMAL.
pub fn period_type_of(
    offer_type: Option<i64>,
    offer_discount_type: Option<&str>,
    price: Option<i64>,
) -> PeriodType {
    let Some(offer_type) = offer_type.filter(|value| *value != 0) else {
        return PeriodType::Normal;
    };
    let free = offer_discount_type == Some("FREE_TRIAL") || price == Some(0);
    if free {
        return PeriodType::Trial;
    }
    if offer_type == 1 || offer_type == 3 {
        PeriodType::Intro
    } else {
        PeriodType::Normal
    }
}

/// The offer of a period, from Apple's `offerType`:
/// 1 introductory (free when free), 2 promotional, 3 offer code, 4 win-back.
pub fn offer_of(
    offer_type: Option<i64>,
    offer_identifier: Option<&str>,
    offer_discount_type: Option<&str>,
    price: Option<i64>,
) -> Offer {
    let free = offer_discount_type == Some("FREE_TRIAL") || price == Some(0);
    let offer_type = match offer_type {
        Some(1) if free => Some(OfferType::FreeTrial),
        Some(1) => Some(OfferType::Introductory),
        Some(2) => Some(OfferType::Promotional),
        Some(3) => Some(OfferType::OfferCode),
        Some(4) => Some(OfferType::WinBack),
        _ => None,
    };
    Offer {
        offer_id: offer_type.and(offer_identifier.map(str::to_owned)),
        offer_type,
    }
}

/// The product plan identifier of an App Store transaction: `monthly` for Apple's `MONTHLY` billing
/// plan. Up-front billing, a missing field (before iOS 26.4) and values Apple may add give none, as
/// iOS does.
pub fn billing_plan_of(billing_plan_type: Option<&str>) -> Option<String> {
    (billing_plan_type == Some("MONTHLY")).then(|| "monthly".to_owned())
}

/// An amount in milliunits and its currency, when both are named.
pub fn price_of(price: Option<i64>, currency: Option<&str>) -> Option<Price> {
    let price = price?;
    let currency = currency.filter(|currency| !currency.is_empty())?;
    Some(Price {
        amount: price as f64 / 1000.0,
        currency: currency.to_owned(),
        tax: None,
    })
}

/// Maps a verified transaction (plus renewal info, when known) to what the purchase service stores.
pub fn from_transaction(
    tx: &AppleTransaction,
    options: &MapOptions<'_>,
) -> Result<VerifiedPurchase, MapError> {
    let purchase_date = date_ms(tx.purchase_date.ok_or(MapError::NotATransaction)?)?;
    let price = tx.price();
    let country_code = tx.country_code();
    if !tx.is_subscription() {
        return Ok(VerifiedPurchase::NonSubscription(VerifiedOneTime {
            store: options.store,
            product_identifier: tx.product_id().to_owned(),
            store_transaction_id: tx.transaction_id().to_owned(),
            is_sandbox: tx.is_sandbox(),
            is_consumable: tx.is_consumable(),
            purchase_date,
            refunded_at: optional_date_ms(tx.revocation_date)?,
            price,
            country_code,
            app_account_token: tx.app_account_token.clone(),
            revocation_reason: tx.revocation_reason,
        }));
    }

    let renewal = options.renewal;
    let expires_date = optional_date_ms(tx.expires_date)?;
    let grace = optional_date_ms(renewal.and_then(|renewal| renewal.grace_period_expires_date))?;
    let billing_issue = options
        .overrides
        .billing_issue
        .unwrap_or_else(|| renewal.is_some_and(AppleRenewalInfo::billing_retry));
    // A billing failure also counts as a cancellation, as RevenueCat reports it.
    let unsubscribed = match options.overrides.auto_renew {
        Some(auto_renew) => !auto_renew,
        None => renewal.and_then(|renewal| renewal.auto_renew_status) == Some(0),
    } || billing_issue;
    // Renewals fail at the period end, so that is when the billing issue started.
    let failed_at = match expires_date {
        Some(expires) if expires < options.detected_at => expires,
        _ => options.detected_at,
    };
    let billing_issues_detected_at = billing_issue.then(|| {
        options
            .previous
            .and_then(|previous| previous.billing_issues_detected_at)
            .unwrap_or(failed_at)
    });
    let unsubscribe_detected_at = unsubscribed.then(|| {
        options
            .previous
            .and_then(|previous| previous.unsubscribe_detected_at)
            .or(billing_issues_detected_at)
            .unwrap_or(options.detected_at)
    });
    let grace_period_expires_date = match (billing_issue, grace) {
        (true, Some(grace)) if expires_date.is_none_or(|expires| grace > expires) => Some(grace),
        _ => None,
    };
    let offer = tx.offer();

    let price_increase_status = match options.overrides.price_increase {
        Some(status) => Reported::Present(status),
        None => match renewal {
            Some(renewal) => match renewal.price_increase() {
                Some(status) => Reported::Present(status),
                None => Reported::Absent,
            },
            None => Reported::Unstated,
        },
    };
    let cancel_reason = match options.overrides.cancel_reason {
        Some(reason) => Reported::Present(reason),
        None => match renewal {
            Some(renewal) => match renewal.cancel_reason() {
                Some(reason) => Reported::Present(reason),
                None => Reported::Absent,
            },
            None => Reported::Unstated,
        },
    };
    let eligible_win_back_offer_ids = match renewal {
        Some(renewal) => Reported::Present(renewal.win_back_offer_ids()),
        None => Reported::Unstated,
    };

    Ok(VerifiedPurchase::Subscription(VerifiedSubscription {
        store: options.store,
        store_key: tx.original_transaction_id().to_owned(),
        product_identifier: tx.product_id().to_owned(),
        product_plan_identifier: tx.billing_plan(),
        is_sandbox: tx.is_sandbox(),
        purchase_date,
        original_purchase_date: optional_date_ms(tx.original_purchase_date)?
            .unwrap_or(purchase_date),
        expires_date,
        period_type: tx.period_type(),
        ownership_type: if tx.in_app_ownership_type.as_deref() == Some("FAMILY_SHARED") {
            OwnershipType::FamilyShared
        } else {
            OwnershipType::Purchased
        },
        unsubscribe_detected_at,
        billing_issues_detected_at,
        grace_period_expires_date,
        refunded_at: optional_date_ms(tx.revocation_date)?,
        store_transaction_id: tx.transaction_id().to_owned(),
        original_transaction_id: tx.original_transaction_id().to_owned(),
        price,
        country_code,
        auto_renew_product_id: renewal.and_then(|renewal| renewal.auto_renew_product_id.clone()),
        price_increase_status,
        cancel_reason,
        offer_type: offer.offer_type,
        offer_id: offer.offer_id,
        eligible_win_back_offer_ids,
        app_account_token: tx.app_account_token.clone(),
        revocation_reason: tx.revocation_reason,
        replaces_store_key: None,
        replaced_expires_date: None,
        auto_resume_date: None,
        chain_transaction_ids: Vec::new(),
        replaced_order_ids: Vec::new(),
        plan_and_offer_unstated: false,
    }))
}

/// The latest transaction of each subscription chain, and every one-time transaction.
///
/// Order is insertion order, like the TypeScript `Map`: chains first in the order their first
/// transaction appeared, then one-time purchases. An upgraded transaction was replaced by the one
/// for the higher product, even when bought at the same moment.
pub fn latest_per_chain(transactions: &[AppleTransaction]) -> Vec<AppleTransaction> {
    let mut chains: Vec<(String, AppleTransaction)> = Vec::new();
    let mut one_time: Vec<(String, AppleTransaction)> = Vec::new();
    for tx in transactions {
        let id = tx.transaction_id().to_owned();
        if !tx.is_subscription() {
            match one_time.iter().position(|(key, _)| *key == id) {
                Some(index) => one_time[index].1 = tx.clone(),
                None => one_time.push((id, tx.clone())),
            }
            continue;
        }
        let key = tx.original_transaction_id().to_owned();
        match chains.iter().position(|(existing, _)| *existing == key) {
            Some(index) => {
                let current = &chains[index].1;
                let cur_upgraded = current.is_upgraded.unwrap_or(false);
                let next_upgraded = tx.is_upgraded.unwrap_or(false);
                let better = (cur_upgraded && !next_upgraded)
                    || (cur_upgraded == next_upgraded
                        && tx.purchase_date.unwrap_or(i64::MIN)
                            > current.purchase_date.unwrap_or(i64::MIN));
                if better {
                    chains[index].1 = tx.clone();
                }
            }
            None => chains.push((key, tx.clone())),
        }
    }
    chains
        .into_iter()
        .map(|(_, tx)| tx)
        .chain(one_time.into_iter().map(|(_, tx)| tx))
        .collect()
}

/// App Store storefronts are ISO 3166-1 alpha-3; RevenueCat reports alpha-2.
pub fn alpha2(code: Option<&str>) -> Option<String> {
    let code = code.filter(|code| !code.is_empty())?;
    let upper = code.to_ascii_uppercase();
    if upper.len() == 2 {
        return Some(upper);
    }
    A3_TO_A2
        .binary_search_by_key(&upper.as_str(), |(alpha3, _)| *alpha3)
        .ok()
        .map(|index| A3_TO_A2[index].1.to_owned())
}

// Sorted by alpha-3, generated from `apps/server/src/stores/apple/map.ts`.
const A3_TO_A2: &[(&str, &str)] = &[
    ("ABW", "AW"),
    ("AFG", "AF"),
    ("AGO", "AO"),
    ("AIA", "AI"),
    ("ALA", "AX"),
    ("ALB", "AL"),
    ("AND", "AD"),
    ("ARE", "AE"),
    ("ARG", "AR"),
    ("ARM", "AM"),
    ("ASM", "AS"),
    ("ATA", "AQ"),
    ("ATF", "TF"),
    ("ATG", "AG"),
    ("AUS", "AU"),
    ("AUT", "AT"),
    ("AZE", "AZ"),
    ("BDI", "BI"),
    ("BEL", "BE"),
    ("BEN", "BJ"),
    ("BES", "BQ"),
    ("BFA", "BF"),
    ("BGR", "BG"),
    ("BHR", "BH"),
    ("BHS", "BS"),
    ("BIH", "BA"),
    ("BLM", "BL"),
    ("BLR", "BY"),
    ("BLZ", "BZ"),
    ("BMU", "BM"),
    ("BOL", "BO"),
    ("BRA", "BR"),
    ("BRB", "BB"),
    ("BRN", "BN"),
    ("BTN", "BT"),
    ("BVT", "BV"),
    ("BWA", "BW"),
    ("CAF", "CF"),
    ("CAN", "CA"),
    ("CCK", "CC"),
    ("CHE", "CH"),
    ("CHL", "CL"),
    ("CHN", "CN"),
    ("CIV", "CI"),
    ("CMR", "CM"),
    ("COD", "CD"),
    ("COG", "CG"),
    ("COK", "CK"),
    ("COL", "CO"),
    ("COM", "KM"),
    ("CPV", "CV"),
    ("CRI", "CR"),
    ("CUB", "CU"),
    ("CUW", "CW"),
    ("CXR", "CX"),
    ("CYM", "KY"),
    ("CYP", "CY"),
    ("CZE", "CZ"),
    ("DEU", "DE"),
    ("DJI", "DJ"),
    ("DMA", "DM"),
    ("DNK", "DK"),
    ("DOM", "DO"),
    ("DZA", "DZ"),
    ("ECU", "EC"),
    ("EGY", "EG"),
    ("ERI", "ER"),
    ("ESH", "EH"),
    ("ESP", "ES"),
    ("EST", "EE"),
    ("ETH", "ET"),
    ("FIN", "FI"),
    ("FJI", "FJ"),
    ("FLK", "FK"),
    ("FRA", "FR"),
    ("FRO", "FO"),
    ("FSM", "FM"),
    ("GAB", "GA"),
    ("GBR", "GB"),
    ("GEO", "GE"),
    ("GGY", "GG"),
    ("GHA", "GH"),
    ("GIB", "GI"),
    ("GIN", "GN"),
    ("GLP", "GP"),
    ("GMB", "GM"),
    ("GNB", "GW"),
    ("GNQ", "GQ"),
    ("GRC", "GR"),
    ("GRD", "GD"),
    ("GRL", "GL"),
    ("GTM", "GT"),
    ("GUF", "GF"),
    ("GUM", "GU"),
    ("GUY", "GY"),
    ("HKG", "HK"),
    ("HMD", "HM"),
    ("HND", "HN"),
    ("HRV", "HR"),
    ("HUN", "HU"),
    ("IDN", "ID"),
    ("IMN", "IM"),
    ("IND", "IN"),
    ("IOT", "IO"),
    ("IRL", "IE"),
    ("IRN", "IR"),
    ("IRQ", "IQ"),
    ("ISL", "IS"),
    ("ISR", "IL"),
    ("ITA", "IT"),
    ("JAM", "JM"),
    ("JEY", "JE"),
    ("JOR", "JO"),
    ("JPN", "JP"),
    ("KAZ", "KZ"),
    ("KEN", "KE"),
    ("KGZ", "KG"),
    ("KHM", "KH"),
    ("KIR", "KI"),
    ("KNA", "KN"),
    ("KOR", "KR"),
    ("KWT", "KW"),
    ("LAO", "LA"),
    ("LBN", "LB"),
    ("LBR", "LR"),
    ("LBY", "LY"),
    ("LCA", "LC"),
    ("LIE", "LI"),
    ("LKA", "LK"),
    ("LSO", "LS"),
    ("LTU", "LT"),
    ("LUX", "LU"),
    ("LVA", "LV"),
    ("MAC", "MO"),
    ("MAF", "MF"),
    ("MAR", "MA"),
    ("MCO", "MC"),
    ("MDA", "MD"),
    ("MDG", "MG"),
    ("MDV", "MV"),
    ("MEX", "MX"),
    ("MHL", "MH"),
    ("MKD", "MK"),
    ("MLI", "ML"),
    ("MLT", "MT"),
    ("MMR", "MM"),
    ("MNE", "ME"),
    ("MNG", "MN"),
    ("MNP", "MP"),
    ("MOZ", "MZ"),
    ("MRT", "MR"),
    ("MSR", "MS"),
    ("MTQ", "MQ"),
    ("MUS", "MU"),
    ("MWI", "MW"),
    ("MYS", "MY"),
    ("MYT", "YT"),
    ("NAM", "NA"),
    ("NCL", "NC"),
    ("NER", "NE"),
    ("NFK", "NF"),
    ("NGA", "NG"),
    ("NIC", "NI"),
    ("NIU", "NU"),
    ("NLD", "NL"),
    ("NOR", "NO"),
    ("NPL", "NP"),
    ("NRU", "NR"),
    ("NZL", "NZ"),
    ("OMN", "OM"),
    ("PAK", "PK"),
    ("PAN", "PA"),
    ("PCN", "PN"),
    ("PER", "PE"),
    ("PHL", "PH"),
    ("PLW", "PW"),
    ("PNG", "PG"),
    ("POL", "PL"),
    ("PRI", "PR"),
    ("PRK", "KP"),
    ("PRT", "PT"),
    ("PRY", "PY"),
    ("PSE", "PS"),
    ("PYF", "PF"),
    ("QAT", "QA"),
    ("REU", "RE"),
    ("ROU", "RO"),
    ("RUS", "RU"),
    ("RWA", "RW"),
    ("SAU", "SA"),
    ("SDN", "SD"),
    ("SEN", "SN"),
    ("SGP", "SG"),
    ("SGS", "GS"),
    ("SHN", "SH"),
    ("SJM", "SJ"),
    ("SLB", "SB"),
    ("SLE", "SL"),
    ("SLV", "SV"),
    ("SMR", "SM"),
    ("SOM", "SO"),
    ("SPM", "PM"),
    ("SRB", "RS"),
    ("SSD", "SS"),
    ("STP", "ST"),
    ("SUR", "SR"),
    ("SVK", "SK"),
    ("SVN", "SI"),
    ("SWE", "SE"),
    ("SWZ", "SZ"),
    ("SXM", "SX"),
    ("SYC", "SC"),
    ("SYR", "SY"),
    ("TCA", "TC"),
    ("TCD", "TD"),
    ("TGO", "TG"),
    ("THA", "TH"),
    ("TJK", "TJ"),
    ("TKL", "TK"),
    ("TKM", "TM"),
    ("TLS", "TL"),
    ("TON", "TO"),
    ("TTO", "TT"),
    ("TUN", "TN"),
    ("TUR", "TR"),
    ("TUV", "TV"),
    ("TWN", "TW"),
    ("TZA", "TZ"),
    ("UGA", "UG"),
    ("UKR", "UA"),
    ("UMI", "UM"),
    ("URY", "UY"),
    ("USA", "US"),
    ("UZB", "UZ"),
    ("VAT", "VA"),
    ("VCT", "VC"),
    ("VEN", "VE"),
    ("VGB", "VG"),
    ("VIR", "VI"),
    ("VNM", "VN"),
    ("VUT", "VU"),
    ("WLF", "WF"),
    ("WSM", "WS"),
    ("XKS", "XK"),
    ("YEM", "YE"),
    ("ZAF", "ZA"),
    ("ZMB", "ZM"),
    ("ZWE", "ZW"),
];

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const T0: i64 = 1_788_264_000_000;
    const DAY: i64 = 86_400_000;

    fn transaction(over: Value) -> AppleTransaction {
        let mut base = json!({
            "transactionId": "2000000001",
            "originalTransactionId": "2000000001",
            "bundleId": "com.example.scanner",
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
        serde_json::from_value(base).expect("a transaction")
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

    fn options(detected_at_ms: i64) -> MapOptions<'static> {
        MapOptions {
            store: Store::AppStore,
            renewal: None,
            detected_at: date_ms(detected_at_ms).expect("date"),
            previous: None,
            overrides: MapOverrides::default(),
        }
    }

    fn subscription(purchase: VerifiedPurchase) -> VerifiedSubscription {
        match purchase {
            VerifiedPurchase::Subscription(subscription) => subscription,
            VerifiedPurchase::NonSubscription(_) => panic!("a subscription"),
        }
    }

    #[test]
    fn maps_a_production_subscription() {
        let tx = transaction(json!({})).normalized().expect("normalized");
        let purchase = subscription(from_transaction(&tx, &options(T0)).expect("maps"));
        assert_eq!(purchase.store, Store::AppStore);
        assert_eq!(purchase.store_key, "2000000001");
        assert_eq!(purchase.product_identifier, "pro_monthly");
        assert!(!purchase.is_sandbox);
        assert_eq!(purchase.period_type, PeriodType::Normal);
        assert_eq!(purchase.ownership_type, OwnershipType::Purchased);
        assert_eq!(purchase.store_transaction_id, "2000000001");
        assert_eq!(purchase.original_transaction_id, "2000000001");
        assert_eq!(purchase.purchase_date.timestamp_millis(), T0);
        assert_eq!(purchase.original_purchase_date.timestamp_millis(), T0);
        assert_eq!(
            purchase.expires_date.map(|date| date.timestamp_millis()),
            Some(T0 + 30 * DAY)
        );
        assert_eq!(purchase.unsubscribe_detected_at, None);
        assert_eq!(purchase.billing_issues_detected_at, None);
        assert_eq!(purchase.refunded_at, None);
        assert_eq!(
            purchase.price.as_ref().map(|price| price.amount),
            Some(9.99)
        );
        assert_eq!(
            purchase.price.as_ref().map(|price| price.currency.as_str()),
            Some("USD")
        );
        assert_eq!(purchase.country_code.as_deref(), Some("US"));
        assert_eq!(purchase.eligible_win_back_offer_ids, Reported::Unstated);
        assert_eq!(purchase.price_increase_status, Reported::Unstated);
        assert_eq!(purchase.cancel_reason, Reported::Unstated);
    }

    #[test]
    fn maps_the_offer_and_period_type_like_revenuecat() {
        assert_eq!(period_type_of(None, None, None), PeriodType::Normal);
        assert_eq!(
            period_type_of(Some(1), Some("FREE_TRIAL"), Some(0)),
            PeriodType::Trial
        );
        assert_eq!(
            period_type_of(Some(1), Some("PAY_UP_FRONT"), Some(1990)),
            PeriodType::Intro
        );
        assert_eq!(
            period_type_of(Some(2), Some("FREE_TRIAL"), Some(0)),
            PeriodType::Trial
        );
        assert_eq!(
            period_type_of(Some(2), Some("PAY_AS_YOU_GO"), Some(490)),
            PeriodType::Normal
        );
        assert_eq!(
            period_type_of(Some(3), Some("FREE_TRIAL"), Some(0)),
            PeriodType::Trial
        );
        assert_eq!(
            period_type_of(Some(3), Some("PAY_AS_YOU_GO"), Some(490)),
            PeriodType::Intro
        );
        assert_eq!(period_type_of(Some(4), None, Some(490)), PeriodType::Normal);

        assert_eq!(
            offer_of(Some(1), Some("intro"), Some("FREE_TRIAL"), Some(0)),
            Offer {
                offer_type: Some(OfferType::FreeTrial),
                offer_id: Some("intro".into())
            }
        );
        assert_eq!(
            offer_of(Some(1), None, Some("PAY_UP_FRONT"), Some(990)),
            Offer {
                offer_type: Some(OfferType::Introductory),
                offer_id: None
            }
        );
        assert_eq!(
            offer_of(Some(2), Some("promo"), None, Some(490)),
            Offer {
                offer_type: Some(OfferType::Promotional),
                offer_id: Some("promo".into())
            }
        );
        assert_eq!(
            offer_of(Some(3), Some("code"), None, Some(490)),
            Offer {
                offer_type: Some(OfferType::OfferCode),
                offer_id: Some("code".into())
            }
        );
        assert_eq!(
            offer_of(Some(4), Some("winback"), None, Some(490)),
            Offer {
                offer_type: Some(OfferType::WinBack),
                offer_id: Some("winback".into())
            }
        );
        assert_eq!(
            offer_of(Some(9), Some("future"), None, Some(490)),
            Offer {
                offer_type: None,
                offer_id: None
            }
        );
    }

    #[test]
    fn maps_the_monthly_billing_plan_and_ignores_others() {
        assert_eq!(billing_plan_of(Some("MONTHLY")), Some("monthly".into()));
        assert_eq!(billing_plan_of(Some("BILLED_UPFRONT")), None);
        assert_eq!(billing_plan_of(None), None);
        assert_eq!(billing_plan_of(Some("QUARTERLY")), None);

        let plan = subscription(
            from_transaction(
                &transaction(json!({ "billingPlanType": "MONTHLY" }))
                    .normalized()
                    .unwrap(),
                &options(T0),
            )
            .unwrap(),
        );
        assert_eq!(plan.product_plan_identifier.as_deref(), Some("monthly"));
        let bare = subscription(
            from_transaction(&transaction(json!({})).normalized().unwrap(), &options(T0)).unwrap(),
        );
        assert_eq!(bare.product_plan_identifier, None);
        let lifetime = from_transaction(
            &transaction(json!({
                "productId": "lifetime",
                "type": "Non-Consumable",
                "expiresDate": null,
                "billingPlanType": "MONTHLY",
            }))
            .normalized()
            .unwrap(),
            &options(T0),
        )
        .unwrap();
        match lifetime {
            VerifiedPurchase::NonSubscription(purchase) => {
                assert_eq!(purchase.product_identifier, "lifetime");
                assert!(!purchase.is_consumable);
            }
            VerifiedPurchase::Subscription(_) => panic!("a one-time purchase"),
        }
    }

    #[test]
    fn maps_consumables_and_non_consumables_as_one_time_purchases() {
        let consumable = from_transaction(
            &transaction(json!({
                "transactionId": "3000000001",
                "productId": "coins_100",
                "type": "Consumable",
                "expiresDate": null,
                "price": 19990,
            }))
            .normalized()
            .unwrap(),
            &options(T0),
        )
        .unwrap();
        match &consumable {
            VerifiedPurchase::NonSubscription(purchase) => {
                assert_eq!(purchase.kind(), PurchaseKind::NonSubscription);
                assert_eq!(purchase.store_transaction_id, "3000000001");
                assert_eq!(purchase.product_identifier, "coins_100");
                assert!(purchase.is_consumable);
                assert!(!purchase.is_sandbox);
                assert_eq!(
                    purchase.price.as_ref().map(|price| price.amount),
                    Some(19.99)
                );
                assert_eq!(purchase.country_code.as_deref(), Some("US"));
            }
            VerifiedPurchase::Subscription(_) => panic!("a one-time purchase"),
        }
        assert_eq!(consumable.store_transaction_id(), "3000000001");

        let lifetime = from_transaction(
            &transaction(json!({
                "transactionId": "3000000002",
                "productId": "lifetime",
                "type": "Non-Consumable",
                "expiresDate": null,
            }))
            .normalized()
            .unwrap(),
            &options(T0),
        )
        .unwrap();
        assert_eq!(lifetime.kind(), PurchaseKind::NonSubscription);
        match lifetime {
            VerifiedPurchase::NonSubscription(purchase) => assert!(!purchase.is_consumable),
            VerifiedPurchase::Subscription(_) => panic!("a one-time purchase"),
        }
    }

    #[test]
    fn family_sharing_and_sandbox_are_reported() {
        let shared = subscription(
            from_transaction(
                &transaction(json!({ "inAppOwnershipType": "FAMILY_SHARED" }))
                    .normalized()
                    .unwrap(),
                &options(T0),
            )
            .unwrap(),
        );
        assert_eq!(shared.ownership_type, OwnershipType::FamilyShared);
        let sandbox = subscription(
            from_transaction(
                &transaction(json!({ "environment": "Sandbox" }))
                    .normalized()
                    .unwrap(),
                &options(T0),
            )
            .unwrap(),
        );
        assert!(sandbox.is_sandbox);
        let xcode = subscription(
            from_transaction(
                &transaction(json!({ "environment": "Xcode" }))
                    .normalized()
                    .unwrap(),
                &options(T0),
            )
            .unwrap(),
        );
        assert!(xcode.is_sandbox);
        let missing = subscription(
            from_transaction(
                &transaction(json!({ "environment": null }))
                    .normalized()
                    .unwrap(),
                &options(T0),
            )
            .unwrap(),
        );
        assert!(missing.is_sandbox);
    }

    #[test]
    fn revocation_becomes_a_refund_and_keeps_the_reason() {
        let refund_at = T0 + 5 * DAY;
        let purchase = subscription(
            from_transaction(
                &transaction(json!({
                    "revocationDate": refund_at,
                    "revocationReason": 0,
                    "signedDate": refund_at,
                }))
                .normalized()
                .unwrap(),
                &options(T0 + 6 * DAY),
            )
            .unwrap(),
        );
        assert_eq!(
            purchase.refunded_at.map(|date| date.timestamp_millis()),
            Some(refund_at)
        );
        assert_eq!(purchase.revocation_reason, Some(0));
    }

    #[test]
    fn billing_retry_sets_the_billing_issue_at_the_period_end_and_the_grace_end() {
        let grace_end = T0 + 46 * DAY;
        let renewal = renewal_info(json!({
            "isInBillingRetryPeriod": true,
            "gracePeriodExpiresDate": grace_end,
            "expirationIntent": 2,
        }));
        let purchase = subscription(
            from_transaction(
                &transaction(json!({})).normalized().unwrap(),
                &MapOptions {
                    renewal: Some(&renewal),
                    detected_at: date_ms(T0 + 31 * DAY).unwrap(),
                    ..options(T0)
                },
            )
            .unwrap(),
        );
        assert_eq!(
            purchase
                .billing_issues_detected_at
                .map(|date| date.timestamp_millis()),
            Some(T0 + 30 * DAY)
        );
        assert_eq!(
            purchase
                .unsubscribe_detected_at
                .map(|date| date.timestamp_millis()),
            Some(T0 + 30 * DAY)
        );
        assert_eq!(
            purchase
                .grace_period_expires_date
                .map(|date| date.timestamp_millis()),
            Some(grace_end)
        );
        assert_eq!(purchase.cancel_reason, Reported::Absent);
    }

    #[test]
    fn stored_detection_times_do_not_move() {
        let first_unsubscribe = date_ms(T0 + 2 * DAY).unwrap();
        let first_issue = date_ms(T0 + 30 * DAY).unwrap();
        let renewal = renewal_info(json!({ "isInBillingRetryPeriod": true }));
        let purchase = subscription(
            from_transaction(
                &transaction(json!({})).normalized().unwrap(),
                &MapOptions {
                    renewal: Some(&renewal),
                    detected_at: date_ms(T0 + 40 * DAY).unwrap(),
                    previous: Some(PreviousDetection {
                        unsubscribe_detected_at: Some(first_unsubscribe),
                        billing_issues_detected_at: Some(first_issue),
                    }),
                    ..options(T0)
                },
            )
            .unwrap(),
        );
        assert_eq!(purchase.unsubscribe_detected_at, Some(first_unsubscribe));
        assert_eq!(purchase.billing_issues_detected_at, Some(first_issue));
    }

    #[test]
    fn auto_renew_off_sets_the_unsubscribe_time() {
        let renewal = renewal_info(json!({ "autoRenewStatus": 0 }));
        let purchase = subscription(
            from_transaction(
                &transaction(json!({})).normalized().unwrap(),
                &MapOptions {
                    renewal: Some(&renewal),
                    detected_at: date_ms(T0 + 10 * DAY).unwrap(),
                    ..options(T0)
                },
            )
            .unwrap(),
        );
        assert_eq!(
            purchase
                .unsubscribe_detected_at
                .map(|date| date.timestamp_millis()),
            Some(T0 + 10 * DAY)
        );
        assert_eq!(purchase.billing_issues_detected_at, None);
    }

    #[test]
    fn notification_overrides_beat_the_renewal_info() {
        let renewal = renewal_info(json!({ "isInBillingRetryPeriod": true, "autoRenewStatus": 0 }));
        let purchase = subscription(
            from_transaction(
                &transaction(json!({})).normalized().unwrap(),
                &MapOptions {
                    renewal: Some(&renewal),
                    overrides: MapOverrides {
                        auto_renew: Some(true),
                        billing_issue: Some(false),
                        ..MapOverrides::default()
                    },
                    ..options(T0)
                },
            )
            .unwrap(),
        );
        assert_eq!(purchase.unsubscribe_detected_at, None);
        assert_eq!(purchase.billing_issues_detected_at, None);
        assert_eq!(purchase.grace_period_expires_date, None);
    }

    #[test]
    fn price_increase_and_declined_increase_come_from_the_renewal_info() {
        let pending = renewal_info(json!({ "priceIncreaseStatus": 0 }));
        let purchase = subscription(
            from_transaction(
                &transaction(json!({})).normalized().unwrap(),
                &MapOptions {
                    renewal: Some(&pending),
                    ..options(T0)
                },
            )
            .unwrap(),
        );
        assert_eq!(
            purchase.price_increase_status,
            Reported::Present(PriceIncreaseStatus::Pending)
        );

        let accepted = renewal_info(json!({ "priceIncreaseStatus": 1, "expirationIntent": 3 }));
        let purchase = subscription(
            from_transaction(
                &transaction(json!({})).normalized().unwrap(),
                &MapOptions {
                    renewal: Some(&accepted),
                    ..options(T0)
                },
            )
            .unwrap(),
        );
        assert_eq!(
            purchase.price_increase_status,
            Reported::Present(PriceIncreaseStatus::Accepted)
        );
        assert_eq!(
            purchase.cancel_reason,
            Reported::Present(SubscriptionCancelReason::PriceIncrease)
        );

        let neither = renewal_info(json!({}));
        let purchase = subscription(
            from_transaction(
                &transaction(json!({})).normalized().unwrap(),
                &MapOptions {
                    renewal: Some(&neither),
                    ..options(T0)
                },
            )
            .unwrap(),
        );
        assert_eq!(purchase.price_increase_status, Reported::Absent);
        assert_eq!(purchase.cancel_reason, Reported::Absent);
    }

    #[test]
    fn win_back_offers_are_filtered_to_strings() {
        let renewal =
            renewal_info(json!({ "eligibleWinBackOfferIds": ["winback_1", 7, "winback_2", null] }));
        let purchase = subscription(
            from_transaction(
                &transaction(json!({})).normalized().unwrap(),
                &MapOptions {
                    renewal: Some(&renewal),
                    ..options(T0)
                },
            )
            .unwrap(),
        );
        assert_eq!(
            purchase.eligible_win_back_offer_ids,
            Reported::Present(vec!["winback_1".into(), "winback_2".into()])
        );
        let not_a_list = renewal_info(json!({ "eligibleWinBackOfferIds": "none" }));
        let purchase = subscription(
            from_transaction(
                &transaction(json!({})).normalized().unwrap(),
                &MapOptions {
                    renewal: Some(&not_a_list),
                    ..options(T0)
                },
            )
            .unwrap(),
        );
        assert_eq!(
            purchase.eligible_win_back_offer_ids,
            Reported::Present(Vec::new())
        );
    }

    #[test]
    fn latest_per_chain_keeps_the_newest_period_and_every_one_time_purchase() {
        let first = transaction(json!({})).normalized().unwrap();
        let renewal = transaction(json!({
            "transactionId": "2000000011",
            "purchaseDate": T0 + 30 * DAY,
            "expiresDate": T0 + 60 * DAY,
            "signedDate": T0 + 30 * DAY,
        }))
        .normalized()
        .unwrap();
        let upgrade = transaction(json!({
            "transactionId": "2000000012",
            "productId": "pro_annual",
            "purchaseDate": T0 + 10 * DAY,
            "expiresDate": T0 + 375 * DAY,
            "isUpgraded": true,
        }))
        .normalized()
        .unwrap();
        let lifetime = transaction(json!({
            "transactionId": "3000000009",
            "productId": "lifetime",
            "type": "Non-Consumable",
            "expiresDate": null,
        }))
        .normalized()
        .unwrap();
        let latest = latest_per_chain(&[
            first.clone(),
            renewal.clone(),
            upgrade.clone(),
            lifetime.clone(),
        ]);
        let ids: Vec<&str> = latest
            .iter()
            .map(AppleTransaction::transaction_id)
            .collect();
        // The upgrade was replaced by the later renewal: a transaction marked `isUpgraded` never wins
        // over one that is not.
        assert_eq!(ids, ["2000000011", "3000000009"]);
        // The first period stays: an `isUpgraded` transaction only replaces one that is upgraded too.
        let latest = latest_per_chain(&[first, upgrade]);
        assert_eq!(latest[0].transaction_id(), "2000000001");
    }

    #[test]
    fn alpha2_reads_storefronts_and_already_short_codes() {
        assert_eq!(alpha2(Some("USA")).as_deref(), Some("US"));
        assert_eq!(alpha2(Some("ESP")).as_deref(), Some("ES"));
        assert_eq!(alpha2(Some("usa")).as_deref(), Some("US"));
        assert_eq!(alpha2(Some("fr")).as_deref(), Some("FR"));
        assert_eq!(alpha2(Some("XKS")).as_deref(), Some("XK"));
        assert_eq!(alpha2(Some("ZZZ")), None);
        assert_eq!(alpha2(Some("")), None);
        assert_eq!(alpha2(None), None);
    }

    #[test]
    fn the_country_table_is_sorted_and_complete() {
        assert!(A3_TO_A2.windows(2).all(|pair| pair[0].0 < pair[1].0));
        assert_eq!(A3_TO_A2.len(), 248);
        assert!(
            A3_TO_A2
                .iter()
                .all(|(alpha3, alpha2)| alpha3.len() == 3 && alpha2.len() == 2)
        );
    }

    #[test]
    fn normalized_fills_original_ids_and_rejects_non_transactions() {
        let tx = serde_json::from_value::<AppleTransaction>(json!({
            "transactionId": "1",
            "productId": "pro",
            "purchaseDate": T0,
            "type": "Auto-Renewable Subscription",
        }))
        .unwrap()
        .normalized()
        .unwrap();
        assert_eq!(tx.original_transaction_id(), "1");
        assert_eq!(tx.original_purchase_date, Some(T0));

        for missing in ["transactionId", "productId", "purchaseDate"] {
            let mut value = json!({
                "transactionId": "1",
                "productId": "pro",
                "purchaseDate": T0,
            });
            value.as_object_mut().unwrap().remove(missing);
            let tx: AppleTransaction = serde_json::from_value(value).unwrap();
            assert_eq!(tx.normalized(), Err(MapError::NotATransaction), "{missing}");
        }
        let empty = serde_json::from_value::<AppleTransaction>(json!({
            "transactionId": "",
            "productId": "pro",
            "purchaseDate": T0,
        }))
        .unwrap();
        assert_eq!(empty.normalized(), Err(MapError::NotATransaction));
    }

    #[test]
    fn an_invalid_date_is_an_error_not_a_wrong_purchase() {
        let tx = transaction(json!({ "purchaseDate": i64::MAX })).normalized();
        // `i64::MAX` is still a number; the mapping refuses a timestamp `DateTime` cannot hold.
        match tx {
            Ok(tx) => assert_eq!(
                from_transaction(&tx, &options(T0)),
                Err(MapError::InvalidDate(i64::MAX))
            ),
            Err(error) => panic!("normalized: {error}"),
        }
    }

    #[test]
    fn reported_maps_undefined_null_and_values() {
        assert_eq!(Reported::<u8>::Unstated.present(), None);
        assert_eq!(Reported::<u8>::Absent.present(), None);
        assert_eq!(Reported::Present(3).present(), Some(&3));
        assert_eq!(Reported::Present(3).into_option(), Some(3));
        assert!(Reported::<u8>::Unstated.is_unstated());
    }
}
