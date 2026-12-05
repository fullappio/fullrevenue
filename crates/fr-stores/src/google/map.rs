//! `SubscriptionPurchaseV2` / `ProductPurchase` → the verified purchase the pipeline stores.
//!
//! Ported from `apps/server/src/stores/google/map.ts`. The mapping is a pure function of the Play
//! payload, the catalog (product type and duration) and the clock the caller passes: no I/O, no
//! database, no global state.
//!
//! What the snapshot cannot say — whether this order is new, what the stored chain knew — is left
//! to [`crate::google::sync`].

use std::collections::BTreeMap;

use chrono::{DateTime, Datelike, Duration, Utc};
use fr_core::{OfferType, PeriodType, Price, PriceIncreaseStatus, Store, SubscriptionCancelReason};

use crate::google::api::{
    AutoRenewingPlan, LineItem, Money, OfferPhase, ProductPurchase, SubscriptionPurchaseV2,
};

/// Play's subscription replacement states (`subscriptionState`).
pub const S_PENDING: &str = "SUBSCRIPTION_STATE_PENDING";
pub const S_ACTIVE: &str = "SUBSCRIPTION_STATE_ACTIVE";
pub const S_PAUSED: &str = "SUBSCRIPTION_STATE_PAUSED";
pub const S_GRACE: &str = "SUBSCRIPTION_STATE_IN_GRACE_PERIOD";
pub const S_ON_HOLD: &str = "SUBSCRIPTION_STATE_ON_HOLD";
pub const S_CANCELED: &str = "SUBSCRIPTION_STATE_CANCELED";
pub const S_EXPIRED: &str = "SUBSCRIPTION_STATE_EXPIRED";
pub const S_PENDING_CANCELED: &str = "SUBSCRIPTION_STATE_PENDING_PURCHASE_CANCELED";

/// `acknowledgementState` of a purchase Google still expects to be acknowledged.
pub const ACKNOWLEDGEMENT_STATE_PENDING: &str = "ACKNOWLEDGEMENT_STATE_PENDING";
/// `acknowledgementState` of an acknowledged purchase.
pub const ACKNOWLEDGEMENT_STATE_ACKNOWLEDGED: &str = "ACKNOWLEDGEMENT_STATE_ACKNOWLEDGED";

/// `purchaseState` of a completed one-time purchase.
pub const PURCHASE_STATE_PURCHASED: i64 = 0;
/// `purchaseState` of a refunded or cancelled one-time purchase.
pub const PURCHASE_STATE_CANCELED: i64 = 1;
/// `purchaseState` of a one-time purchase waiting for payment.
pub const PURCHASE_STATE_PENDING: i64 = 2;

/// The catalog facts Google cannot tell us (`Catalog` in the TypeScript).
pub trait Catalog {
    /// The product's FullRevenue type (`subscription`, `consumable`, `non_consumable`, …).
    fn product_type(&self, store_id: &str) -> Option<&str>;
    /// The product's ISO 8601 period (`P1M`, `P1Y`, …), when it has one.
    fn product_duration(&self, store_id: &str) -> Option<&str>;
}

/// A small in-memory [`Catalog`] for tests and adapters that already loaded the product rows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CatalogMap {
    types: BTreeMap<String, String>,
    durations: BTreeMap<String, String>,
}

impl CatalogMap {
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a product: its type and, for subscriptions, its billing period.
    pub fn with_product(
        mut self,
        store_id: impl Into<String>,
        product_type: impl Into<String>,
        duration: Option<&str>,
    ) -> Self {
        self.insert(store_id, product_type, duration);
        self
    }

    pub fn insert(
        &mut self,
        store_id: impl Into<String>,
        product_type: impl Into<String>,
        duration: Option<&str>,
    ) {
        let store_id = store_id.into();
        self.types.insert(store_id.clone(), product_type.into());
        match duration {
            Some(duration) => {
                self.durations.insert(store_id, duration.to_owned());
            }
            None => {
                self.durations.remove(&store_id);
            }
        }
    }
}

impl Catalog for CatalogMap {
    fn product_type(&self, store_id: &str) -> Option<&str> {
        self.types.get(store_id).map(String::as_str)
    }

    fn product_duration(&self, store_id: &str) -> Option<&str> {
        self.durations.get(store_id).map(String::as_str)
    }
}

/// What the device posted about this purchase (the receipt path only).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Posted {
    pub product_id: Option<String>,
    pub price: Option<f64>,
    pub currency: Option<String>,
}

/// The offer of the current period: a type and the store's offer id (both absent with no offer).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Offer {
    pub offer_type: Option<OfferType>,
    pub offer_id: Option<String>,
}

/// A field a store may leave out. Google's cancellation context distinguishes "the customer gave an
/// answer" from "there was no cancellation" (`Absent`, clear the stored answer) and "the cancellation
/// came without a survey" (`Unstated`, keep what is stored) — the TypeScript's `reason ?? undefined`
/// versus `?? null`.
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

/// `VerifiedSubscription` (`stores/types.ts`), the fields Google Play sets.
#[derive(Debug, Clone, PartialEq)]
pub struct VerifiedSubscription {
    pub store: Store,
    pub store_key: String,
    pub product_identifier: String,
    pub product_plan_identifier: Option<String>,
    pub is_sandbox: bool,
    pub purchase_date: DateTime<Utc>,
    pub original_purchase_date: DateTime<Utc>,
    pub expires_date: Option<DateTime<Utc>>,
    pub period_type: PeriodType,
    pub unsubscribe_detected_at: Option<DateTime<Utc>>,
    pub billing_issues_detected_at: Option<DateTime<Utc>>,
    pub grace_period_expires_date: Option<DateTime<Utc>>,
    pub refunded_at: Option<DateTime<Utc>>,
    pub auto_resume_date: Option<DateTime<Utc>>,
    pub store_transaction_id: String,
    pub original_transaction_id: Option<String>,
    pub price: Option<Price>,
    pub country_code: Option<String>,
    pub auto_renew_product_id: Option<String>,
    /// Why auto-renew is off beyond the customer turning it off.
    pub cancel_reason: Option<SubscriptionCancelReason>,
    /// Google's cancel survey answer, kept for the chart and never sent on webhooks.
    pub cancel_survey_reason: Reported<String>,
    /// An outstanding price increase.
    pub price_increase_status: Option<PriceIncreaseStatus>,
    /// The purchase token this one replaced (upgrade, downgrade or resubscribe).
    pub replaces_store_key: Option<String>,
    /// When the replaced chain ended, once the adapter has read it.
    pub replaced_expires_date: Option<DateTime<Utc>>,
    /// Order ids of the replaced token, for matching a chain imported by order id.
    pub replaced_order_ids: Option<Vec<String>>,
    /// The offer this period was bought with, and the store's offer id.
    pub offer_type: Option<OfferType>,
    pub offer_id: Option<String>,
}

impl VerifiedSubscription {
    pub fn kind(&self) -> PurchaseKind {
        PurchaseKind::Subscription
    }
}

/// `VerifiedOneTime`: a one-time purchase proven by a store read.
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
}

/// The inputs every mapping needs.
#[derive(Clone, Copy)]
pub struct MapContext<'a> {
    pub catalog: &'a dyn Catalog,
    pub now: DateTime<Utc>,
    pub posted: Option<&'a Posted>,
}

/// Why a Play payload cannot be mapped.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum MapError {
    #[error("Google returned a subscription without line items.")]
    MissingLineItems,
}

/// `Money` as a price, when a currency is named.
pub fn money_to_price(money: Option<&Money>) -> Option<Price> {
    money.and_then(Money::to_price)
}

/// Whether an order id is a renewal (`GPA.1234-5678-9012-34567..0`).
pub fn is_renewal_order(order_id: Option<&str>) -> bool {
    order_id.is_some_and(|order_id| renewal_suffix_start(order_id).is_some())
}

/// The first order id of a renewal chain: the `..N` suffix removed.
pub fn base_order_id(order_id: &str) -> &str {
    match renewal_suffix_start(order_id) {
        Some(index) => &order_id[..index],
        None => order_id,
    }
}

/// The byte index where `/\.\.\d+$/` starts.
fn renewal_suffix_start(order_id: &str) -> Option<usize> {
    let bytes = order_id.as_bytes();
    (0..bytes.len()).find(|&index| {
        bytes.get(index) == Some(&b'.')
            && bytes.get(index + 1) == Some(&b'.')
            && index + 2 < bytes.len()
            && bytes[index + 2..].iter().all(u8::is_ascii_digit)
    })
}

/// The line item FullRevenue tracks (single-item subscriptions are the norm).
pub fn line_item_of(subscription: &SubscriptionPurchaseV2) -> Option<&LineItem> {
    subscription
        .line_items
        .as_ref()
        .and_then(|items| items.first())
}

/// The order id of the period paid for now; during grace or hold the pending renewal is not counted.
pub fn current_order_id(subscription: &SubscriptionPurchaseV2, token: &str) -> String {
    line_item_of(subscription)
        .and_then(|item| item.latest_successful_order_id.clone())
        .or_else(|| subscription.latest_order_id.clone())
        .unwrap_or_else(|| token.to_owned())
}

/// The period type of the current order.
pub fn period_type_of(subscription: &SubscriptionPurchaseV2, order_id: &str) -> PeriodType {
    let item = line_item_of(subscription);
    if let Some(phase) = item.and_then(|item| item.offer_phase.as_ref()) {
        if phase.free_trial.is_some() {
            return PeriodType::Trial;
        }
        if phase.introductory_price.is_some() {
            return PeriodType::Intro;
        }
        return if item.is_some_and(|item| item.prepaid_plan.is_some()) {
            PeriodType::Prepaid
        } else {
            PeriodType::Normal
        };
    }
    if item.is_some_and(|item| item.prepaid_plan.is_some()) {
        return PeriodType::Prepaid;
    }
    // Without offerPhase, an offer only describes the first period: renewals are full price.
    let offer_id = item
        .and_then(|item| item.offer_details.as_ref())
        .and_then(|details| details.offer_id.as_deref())
        .filter(|offer_id| !offer_id.is_empty());
    if offer_id.is_none() || is_renewal_order(Some(order_id)) {
        return PeriodType::Normal;
    }
    let tags = item
        .and_then(|item| item.offer_details.as_ref())
        .and_then(|details| details.offer_tags.as_ref())
        .map(|tags| tags.join(" ").to_lowercase())
        .unwrap_or_default();
    if tags.contains("intro") || tags.contains("discount") {
        PeriodType::Intro
    } else {
        PeriodType::Trial
    }
}

/// The offer of the current period. A free-trial or introductory-price phase names itself; without
/// `offerPhase` the first order follows the period type and a renewal order is `unspecified`.
pub fn offer_of(subscription: &SubscriptionPurchaseV2, order_id: &str) -> Offer {
    let item = line_item_of(subscription);
    let Some(offer_id) = item
        .and_then(|item| item.offer_details.as_ref())
        .and_then(|details| details.offer_id.clone())
        .filter(|offer_id| !offer_id.is_empty())
    else {
        return Offer::default();
    };
    let offer_type = match item.and_then(|item| item.offer_phase.as_ref()) {
        Some(phase) => offer_type_of_phase(phase),
        None if is_renewal_order(Some(order_id)) => Some(OfferType::Unspecified),
        None if period_type_of(subscription, order_id) == PeriodType::Trial => {
            Some(OfferType::FreeTrial)
        }
        None => Some(OfferType::Introductory),
    };
    Offer {
        offer_id: offer_type.map(|_| offer_id),
        offer_type,
    }
}

fn offer_type_of_phase(phase: &OfferPhase) -> Option<OfferType> {
    if phase.free_trial.is_some() {
        Some(OfferType::FreeTrial)
    } else if phase.introductory_price.is_some() {
        Some(OfferType::Introductory)
    } else if phase.base_price.is_some() {
        None
    } else {
        Some(OfferType::Unspecified)
    }
}

/// Start of the current paid period. The first order starts at `startTime`; a renewal starts one
/// base-plan period before the expiry when the catalog knows the period, otherwise now (notifications
/// arrive at renewal time).
fn period_start(
    subscription: &SubscriptionPurchaseV2,
    order_id: &str,
    catalog: &dyn Catalog,
    now: DateTime<Utc>,
) -> DateTime<Utc> {
    let item = line_item_of(subscription);
    let start = parse_date(subscription.start_time.as_deref()).unwrap_or(now);
    if !is_renewal_order(Some(order_id)) {
        return start;
    }
    let expiry = item.and_then(|item| parse_date(item.expiry_time.as_deref()));
    let plan = item
        .and_then(|item| item.offer_details.as_ref())
        .and_then(|details| details.base_plan_id.as_deref())
        .filter(|plan| !plan.is_empty());
    let plan_duration = match (plan, item.and_then(|item| item.product_id.as_deref())) {
        (Some(plan), Some(product)) => catalog.product_duration(&format!("{product}:{plan}")),
        _ => None,
    };
    let bare_duration = item
        .and_then(|item| item.product_id.as_deref())
        .and_then(|product| catalog.product_duration(product));
    let duration = plan_duration
        .or(bare_duration)
        .filter(|duration| !duration.is_empty());
    let period_start = match (duration, expiry) {
        (Some(duration), Some(expiry)) => add_duration(expiry, duration, -1).unwrap_or(now),
        _ => match expiry {
            Some(expiry) => now.min(expiry),
            None => now,
        },
    };
    period_start.max(start)
}

/// `SubscriptionPurchaseV2` → one subscription chain keyed by purchase token.
///
/// Google's state becomes RevenueCat's fields:
/// - `IN_GRACE_PERIOD`: billing issue now, grace until the line item expiry (access continues);
/// - `ON_HOLD`: billing issue, access ended;
/// - `PAUSED`: auto-resume date from `pausedStateContext`, access ended;
/// - `CANCELED` and a turned-off auto-renew: unsubscribe detected at the user's cancel time;
/// - a replacement (upgrade/downgrade) cancellation is not a customer cancellation.
pub fn map_subscription(
    subscription: &SubscriptionPurchaseV2,
    token: &str,
    context: MapContext<'_>,
) -> Result<VerifiedSubscription, MapError> {
    let now = context.now;
    let item = line_item_of(subscription);
    let Some(product_id) = item
        .and_then(|item| item.product_id.clone())
        .filter(|product_id| !product_id.is_empty())
    else {
        return Err(MapError::MissingLineItems);
    };
    let state = subscription
        .subscription_state
        .as_deref()
        .unwrap_or(S_ACTIVE);
    let order_id = current_order_id(subscription, token);
    let expiry = item
        .and_then(|item| parse_date(item.expiry_time.as_deref()))
        .unwrap_or(now);
    let period_type = period_type_of(subscription, &order_id);
    let cancel = subscription.canceled_state_context.as_ref();
    let replaced = cancel.is_some_and(|cancel| cancel.replacement_cancellation.is_some());
    let auto_renew_off = item
        .and_then(|item| item.auto_renewing_plan.as_ref())
        .and_then(|plan| plan.auto_renew_enabled)
        == Some(false);

    let mut expires_date = expiry;
    let mut billing_issues_detected_at = None;
    let mut grace_period_expires_date = None;
    let mut auto_resume_date = None;
    let mut unsubscribe_detected_at = None;

    if !replaced
        && (state == S_CANCELED || state == S_EXPIRED || auto_renew_off || cancel.is_some())
    {
        unsubscribe_detected_at = cancel
            .and_then(|cancel| cancel.user_initiated_cancellation.as_ref())
            .and_then(|cancellation| parse_date(cancellation.cancel_time.as_deref()))
            .or_else(|| {
                if state == S_EXPIRED {
                    Some(expiry.min(now))
                } else {
                    Some(now)
                }
            });
    }
    if state == S_GRACE {
        billing_issues_detected_at = Some(now);
        grace_period_expires_date = Some(expiry);
        // A failed renewal also turns renewal off until the payment is fixed.
        if unsubscribe_detected_at.is_none() {
            unsubscribe_detected_at = Some(now);
        }
    } else if state == S_ON_HOLD {
        billing_issues_detected_at = Some(now);
        if unsubscribe_detected_at.is_none() {
            unsubscribe_detected_at = Some(now);
        }
        expires_date = expiry.min(now);
    } else if state == S_PAUSED {
        auto_resume_date = subscription
            .paused_state_context
            .as_ref()
            .and_then(|paused| parse_date(paused.auto_resume_time.as_deref()));
        expires_date = expiry.min(now);
    }

    let posted = context
        .posted
        .filter(|posted| posted_matches(posted, &product_id));
    let plan = item.and_then(|item| item.auto_renewing_plan.as_ref());
    let price_increase_status = price_increase_of(plan);
    // Who turned renewal off: the developer, or the system (a declined price increase or a failed charge).
    let cancel_reason = if unsubscribe_detected_at.is_none() {
        None
    } else if cancel.is_some_and(|cancel| cancel.developer_initiated_cancellation.is_some()) {
        Some(SubscriptionCancelReason::DeveloperInitiated)
    } else if cancel.is_some_and(|cancel| cancel.system_initiated_cancellation.is_some()) {
        Some(
            if price_increase_status == Some(PriceIncreaseStatus::Pending) {
                SubscriptionCancelReason::PriceIncrease
            } else {
                SubscriptionCancelReason::BillingError
            },
        )
    } else {
        None
    };
    let recurring = plan
        .and_then(|plan| plan.recurring_price.as_ref())
        .and_then(Money::to_price);
    let price = if period_type == PeriodType::Trial {
        let currency = posted
            .and_then(|posted| posted.currency.clone())
            .filter(|currency| !currency.is_empty())
            .or_else(|| recurring.as_ref().map(|price| price.currency.clone()));
        currency.map(|currency| Price {
            amount: 0.0,
            currency,
            tax: None,
        })
    } else if let Some(posted) = posted.filter(|posted| {
        posted.price.is_some()
            && posted
                .currency
                .as_deref()
                .is_some_and(|currency| !currency.is_empty())
    }) {
        Some(Price {
            amount: posted.price.unwrap_or(0.0),
            currency: posted.currency.clone().unwrap_or_default(),
            tax: None,
        })
    } else if period_type == PeriodType::Normal {
        recurring
    } else {
        None
    };

    let survey = cancel
        .and_then(|cancel| cancel.user_initiated_cancellation.as_ref())
        .and_then(|cancellation| cancellation.cancel_survey_result.as_ref())
        .and_then(|result| result.reason.clone());
    let cancel_survey_reason = match survey {
        Some(reason) => Reported::Present(reason),
        None if unsubscribe_detected_at.is_some() => Reported::Unstated,
        None => Reported::Absent,
    };
    let offer = offer_of(subscription, &order_id);

    Ok(VerifiedSubscription {
        store: Store::PlayStore,
        store_key: token.to_owned(),
        product_identifier: product_id.clone(),
        product_plan_identifier: item
            .and_then(|item| item.offer_details.as_ref())
            .and_then(|details| details.base_plan_id.clone()),
        is_sandbox: subscription.test_purchase.is_some(),
        purchase_date: period_start(subscription, &order_id, context.catalog, now),
        original_purchase_date: parse_date(subscription.start_time.as_deref()).unwrap_or(now),
        expires_date: Some(expires_date),
        period_type,
        unsubscribe_detected_at,
        billing_issues_detected_at,
        grace_period_expires_date,
        refunded_at: None,
        auto_resume_date,
        store_transaction_id: order_id.clone(),
        original_transaction_id: Some(base_order_id(&order_id).to_owned()),
        price,
        country_code: subscription.region_code.clone(),
        auto_renew_product_id: item
            .and_then(|item| item.deferred_item_replacement.as_ref())
            .and_then(|replacement| replacement.product_id.clone())
            .or(Some(product_id)),
        cancel_reason,
        cancel_survey_reason,
        price_increase_status,
        replaces_store_key: subscription.linked_purchase_token.clone(),
        replaced_expires_date: None,
        replaced_order_ids: None,
        offer_type: offer.offer_type,
        offer_id: offer.offer_id,
    })
}

fn posted_matches(posted: &Posted, product_id: &str) -> bool {
    posted
        .product_id
        .as_deref()
        .is_none_or(|posted| posted.is_empty() || posted == product_id)
}

/// Price increase consent from Google's state: a `PRICE_INCREASE` change that is `OUTSTANDING`, or a
/// price step-up that is `PENDING`, needs consent; `CONFIRMED` means the customer accepted. Applied,
/// cancelled, decreases and opt-out increases leave nothing outstanding.
pub fn price_increase_of(plan: Option<&AutoRenewingPlan>) -> Option<PriceIncreaseStatus> {
    let step = plan
        .and_then(|plan| plan.price_step_up_consent_details.as_ref())
        .and_then(|details| details.state.as_deref());
    if step == Some("PENDING") {
        return Some(PriceIncreaseStatus::Pending);
    }
    if step == Some("CONFIRMED") {
        return Some(PriceIncreaseStatus::Accepted);
    }
    let change = plan.and_then(|plan| plan.price_change_details.as_ref());
    if change.and_then(|change| change.price_change_mode.as_deref()) != Some("PRICE_INCREASE") {
        return None;
    }
    match change.and_then(|change| change.price_change_state.as_deref()) {
        Some("OUTSTANDING") => Some(PriceIncreaseStatus::Pending),
        Some("CONFIRMED") => Some(PriceIncreaseStatus::Accepted),
        _ => None,
    }
}

/// `ProductPurchase` → one-time purchase keyed by order id (the token when Google has no order id).
pub fn map_product(
    purchase: &ProductPurchase,
    product_id: &str,
    token: &str,
    context: MapContext<'_>,
) -> VerifiedOneTime {
    let posted = context
        .posted
        .filter(|posted| posted_matches(posted, product_id));
    let price = match posted {
        Some(posted)
            if posted.price.is_some()
                && posted
                    .currency
                    .as_deref()
                    .is_some_and(|currency| !currency.is_empty()) =>
        {
            Some(Price {
                amount: posted.price.unwrap_or(0.0),
                currency: posted.currency.clone().unwrap_or_default(),
                tax: None,
            })
        }
        _ => None,
    };
    VerifiedOneTime {
        store: Store::PlayStore,
        product_identifier: product_id.to_owned(),
        store_transaction_id: purchase
            .order_id
            .clone()
            .unwrap_or_else(|| token.to_owned()),
        is_sandbox: purchase.purchase_type == Some(0),
        is_consumable: context.catalog.product_type(product_id) == Some("consumable"),
        purchase_date: purchase
            .purchase_time_millis
            .as_deref()
            .and_then(parse_millis)
            .unwrap_or(context.now),
        refunded_at: (purchase.purchase_state == Some(PURCHASE_STATE_CANCELED))
            .then_some(context.now),
        price,
        country_code: purchase.region_code.clone(),
    }
}

/// Whether a subscription must be acknowledged (Google refunds purchases left unacknowledged for
/// 3 days). Pending and expired states are not acknowledged.
pub fn needs_acknowledgement(subscription: &SubscriptionPurchaseV2) -> bool {
    if subscription.acknowledgement_state.as_deref() != Some(ACKNOWLEDGEMENT_STATE_PENDING) {
        return false;
    }
    let state = subscription
        .subscription_state
        .as_deref()
        .unwrap_or(S_ACTIVE);
    if state == S_PENDING || state == S_PENDING_CANCELED || state == S_EXPIRED {
        return false;
    }
    line_item_of(subscription)
        .and_then(|item| item.product_id.as_deref())
        .is_some_and(|product_id| !product_id.is_empty())
}

/// Non-consumables are acknowledged here; consumables are left for the device to consume (consuming
/// also acknowledges).
pub fn needs_product_acknowledgement(purchase: &ProductPurchase, is_consumable: bool) -> bool {
    !is_consumable
        && purchase.acknowledgement_state == Some(0)
        && purchase.purchase_state == Some(PURCHASE_STATE_PURCHASED)
}

/// A Play timestamp (`2026-09-01T12:00:00.000Z`), truncated to the millisecond JavaScript keeps.
pub fn parse_date(value: Option<&str>) -> Option<DateTime<Utc>> {
    let value = value?;
    let parsed = DateTime::parse_from_rfc3339(value).ok()?;
    DateTime::from_timestamp_millis(parsed.timestamp_millis())
}

/// Epoch milliseconds, as Play sends them for one-time purchases.
pub fn parse_millis(value: &str) -> Option<DateTime<Utc>> {
    DateTime::from_timestamp_millis(value.parse().ok()?)
}

/// `addDuration`: an ISO 8601 `P1W` / `P1M` / `P1Y` / `P3D` added the way JavaScript's
/// `setUTCFullYear` → `setUTCMonth` → `setUTCDate` do, including the end-of-month rollover.
pub fn add_duration(date: DateTime<Utc>, duration: &str, times: i64) -> Option<DateTime<Utc>> {
    let (years, months, weeks, days) = parse_duration(duration)?;
    let naive = date.naive_utc();
    let year = i64::from(naive.year()) + years.checked_mul(times)?;
    let month_index = i64::from(naive.month0()) + months.checked_mul(times)?;
    let year = year + month_index.div_euclid(12);
    let month = u32::try_from(month_index.rem_euclid(12)).ok()? + 1;
    let year = i32::try_from(year).ok()?;
    let first = chrono::NaiveDate::from_ymd_opt(year, month, 1)?;
    let extra_days = i64::from(naive.day() - 1)
        + weeks
            .checked_mul(7)?
            .checked_add(days)?
            .checked_mul(times)?;
    let target = first.checked_add_signed(Duration::days(extra_days))?;
    Some(DateTime::from_naive_utc_and_offset(
        target.and_time(naive.time()),
        Utc,
    ))
}

/// `^P(?:(\d+)Y)?(?:(\d+)M)?(?:(\d+)W)?(?:(\d+)D)?$` groups, in order.
fn parse_duration(duration: &str) -> Option<(i64, i64, i64, i64)> {
    let mut rest = duration.strip_prefix('P')?;
    if rest.is_empty() {
        return Some((0, 0, 0, 0));
    }
    let mut values = [0_i64; 4];
    for (index, unit) in ['Y', 'M', 'W', 'D'].into_iter().enumerate() {
        let Some(position) = rest.find(unit) else {
            continue;
        };
        let digits = &rest[..position];
        if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        values[index] = digits.parse().ok()?;
        rest = &rest[position + unit.len_utf8()..];
    }
    rest.is_empty()
        .then_some((values[0], values[1], values[2], values[3]))
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::google::test_support::{
        at, catalog, from_value, mapped, product, product_value, stamp, subscription,
        subscription_value, t0, utc,
    };
    use chrono::Duration;
    use serde_json::json;

    fn assert_usd(price: Option<&Price>, amount: f64) {
        let price = price.expect("a price");
        assert_eq!(price.currency, "USD");
        assert!(
            (price.amount - amount).abs() < 1e-9,
            "expected {amount}, got {}",
            price.amount
        );
    }

    #[test]
    fn maps_a_normal_subscription() {
        let purchase = mapped(
            &subscription("GPA.1234-5678-9012-34567", t0(), at(30)),
            t0(),
        );
        assert_eq!(purchase.store, Store::PlayStore);
        assert_eq!(purchase.store_key, "tok_pro_1");
        assert_eq!(purchase.product_identifier, "pro");
        assert_eq!(purchase.product_plan_identifier.as_deref(), Some("monthly"));
        assert!(!purchase.is_sandbox);
        assert_eq!(purchase.purchase_date, t0());
        assert_eq!(purchase.original_purchase_date, t0());
        assert_eq!(purchase.expires_date, Some(at(30)));
        assert_eq!(purchase.period_type, PeriodType::Normal);
        assert_eq!(purchase.unsubscribe_detected_at, None);
        assert_eq!(purchase.billing_issues_detected_at, None);
        assert_eq!(purchase.grace_period_expires_date, None);
        assert_eq!(purchase.refunded_at, None);
        assert_eq!(purchase.auto_resume_date, None);
        assert_eq!(purchase.store_transaction_id, "GPA.1234-5678-9012-34567");
        assert_eq!(
            purchase.original_transaction_id.as_deref(),
            Some("GPA.1234-5678-9012-34567")
        );
        assert_usd(purchase.price.as_ref(), 9.99);
        assert_eq!(purchase.country_code.as_deref(), Some("US"));
        assert_eq!(purchase.auto_renew_product_id.as_deref(), Some("pro"));
        assert_eq!(purchase.cancel_reason, None);
        assert_eq!(purchase.price_increase_status, None);
        assert_eq!(purchase.replaces_store_key, None);
        assert_eq!(purchase.offer_type, None);
        assert_eq!(purchase.offer_id, None);
        assert_eq!(purchase.cancel_survey_reason, Reported::Absent);
        assert_eq!(purchase.kind(), PurchaseKind::Subscription);
    }

    #[test]
    fn a_free_trial_offer_is_a_trial_with_a_zero_price_and_a_license_tester_is_sandbox() {
        let mut value = subscription_value("GPA.9", t0(), at(7));
        value["lineItems"][0]["offerDetails"]["offerId"] = json!("free-week");
        value["lineItems"][0]["offerDetails"]["offerTags"] = json!(["freetrial"]);
        value["testPurchase"] = json!({});
        let purchase = mapped(&from_value(value), t0());
        assert_eq!(purchase.period_type, PeriodType::Trial);
        assert!(purchase.is_sandbox);
        assert_eq!(purchase.offer_type, Some(OfferType::FreeTrial));
        assert_eq!(purchase.offer_id.as_deref(), Some("free-week"));
        assert_usd(purchase.price.as_ref(), 0.0);
    }

    #[test]
    fn an_introductory_tag_is_an_introductory_offer() {
        let mut value = subscription_value("GPA.10", t0(), at(30));
        value["lineItems"][0]["offerDetails"]["offerId"] = json!("intro-1");
        value["lineItems"][0]["offerDetails"]["offerTags"] = json!(["INTRO"]);
        let purchase = mapped(&from_value(value), t0());
        assert_eq!(purchase.period_type, PeriodType::Intro);
        assert_eq!(purchase.offer_type, Some(OfferType::Introductory));
        assert_eq!(purchase.offer_id.as_deref(), Some("intro-1"));

        let mut value = subscription_value("GPA.11", t0(), at(30));
        value["lineItems"][0]["offerDetails"]["offerId"] = json!("discount-1");
        value["lineItems"][0]["offerDetails"]["offerTags"] = json!(["discount"]);
        let purchase = mapped(&from_value(value), t0());
        assert_eq!(purchase.period_type, PeriodType::Intro);
        assert_eq!(purchase.offer_type, Some(OfferType::Introductory));
    }

    #[test]
    fn offer_phases_name_the_period_type_and_the_offer() {
        let mut value = subscription_value("GPA.p1", t0(), at(7));
        value["lineItems"][0]["offerDetails"]["offerId"] = json!("trial");
        value["lineItems"][0]["offerPhase"] = json!({"freeTrial": {}});
        let purchase = mapped(&from_value(value), t0());
        assert_eq!(purchase.period_type, PeriodType::Trial);
        assert_eq!(purchase.offer_type, Some(OfferType::FreeTrial));

        let mut value = subscription_value("GPA.p2", t0(), at(7));
        value["lineItems"][0]["offerDetails"]["offerId"] = json!("intro");
        value["lineItems"][0]["offerPhase"] = json!({"introductoryPrice": {}});
        let purchase = mapped(&from_value(value), t0());
        assert_eq!(purchase.period_type, PeriodType::Intro);
        assert_eq!(purchase.offer_type, Some(OfferType::Introductory));

        // A base-price phase is the normal price with no offer.
        let mut value = subscription_value("GPA.p3", t0(), at(30));
        value["lineItems"][0]["offerDetails"]["offerId"] = json!("offer");
        value["lineItems"][0]["offerPhase"] = json!({"basePrice": {}});
        let purchase = mapped(&from_value(value), t0());
        assert_eq!(purchase.period_type, PeriodType::Normal);
        assert_eq!(purchase.offer_type, None);
        assert_eq!(purchase.offer_id, None);

        // Any other phase is an offer of no particular type.
        let mut value = subscription_value("GPA.p4", t0(), at(30));
        value["lineItems"][0]["offerDetails"]["offerId"] = json!("offer");
        value["lineItems"][0]["offerPhase"] = json!({"prorationPeriod": {}});
        let purchase = mapped(&from_value(value), t0());
        assert_eq!(purchase.period_type, PeriodType::Normal);
        assert_eq!(purchase.offer_type, Some(OfferType::Unspecified));
        assert_eq!(purchase.offer_id.as_deref(), Some("offer"));
    }

    #[test]
    fn a_prepaid_plan_is_a_prepaid_period() {
        let mut value = subscription_value("GPA.pre", t0(), at(30));
        value["lineItems"][0]["prepaidPlan"] = json!({"allowExtendAfterTime": stamp(at(30))});
        let purchase = mapped(&from_value(value), t0());
        assert_eq!(purchase.period_type, PeriodType::Prepaid);
    }

    #[test]
    fn a_renewal_starts_one_base_plan_period_before_its_expiry() {
        let mut value = subscription_value("GPA.1..0", t0(), at(61));
        value["lineItems"][0]["offerDetails"]["offerId"] = json!("free-week");
        value["lineItems"][0]["offerDetails"]["offerTags"] = json!(["freetrial"]);
        let purchase = mapped(&from_value(value), t0());
        assert_eq!(purchase.period_type, PeriodType::Normal);
        assert_eq!(purchase.purchase_date, at(30));
        assert_eq!(purchase.original_purchase_date, t0());
        assert_eq!(purchase.expires_date, Some(at(61)));
        assert_eq!(purchase.store_transaction_id, "GPA.1..0");
        assert_eq!(purchase.original_transaction_id.as_deref(), Some("GPA.1"));
        // An offer only describes the first period: the renewal is full price, unspecified.
        assert_eq!(purchase.offer_type, Some(OfferType::Unspecified));
        assert_eq!(purchase.offer_id.as_deref(), Some("free-week"));
        assert_usd(purchase.price.as_ref(), 9.99);
    }

    #[test]
    fn a_renewal_without_a_catalog_duration_starts_at_the_read_time() {
        let mut value = subscription_value("GPA.2..1", t0(), at(61));
        value["lineItems"][0]["offerDetails"]["basePlanId"] = json!("weekly");
        let now = at(30) + Duration::minutes(5);
        let purchase = map_subscription(
            &from_value(value),
            "tok",
            MapContext {
                catalog: &CatalogMap::new(),
                now,
                posted: None,
            },
        )
        .expect("maps");
        assert_eq!(purchase.purchase_date, now);
    }

    #[test]
    fn a_period_start_never_precedes_the_subscription_start() {
        let mut value = subscription_value("GPA.3..0", t0(), at(19));
        value["lineItems"][0]["offerDetails"]["basePlanId"] = json!("monthly");
        let purchase = mapped(&from_value(value), t0());
        // 19 days minus P1M would be before the start (September 1): the start wins.
        assert_eq!(purchase.purchase_date, t0());
    }

    #[test]
    fn durations_roll_over_like_javascript() {
        assert_eq!(
            add_duration(utc(2026, 1, 31, 12), "P1M", 1),
            Some(utc(2026, 3, 3, 12))
        );
        assert_eq!(
            add_duration(utc(2024, 2, 29, 12), "P1Y", 1),
            Some(utc(2025, 3, 1, 12))
        );
        assert_eq!(add_duration(t0(), "P1W", 1), Some(at(7)));
        assert_eq!(add_duration(t0(), "P3D", 2), Some(at(6)));
        assert_eq!(add_duration(t0(), "P", 1), Some(t0()));
        assert!(add_duration(t0(), "1 month", 1).is_none());
        assert!(add_duration(t0(), "PT1H", 1).is_none());
        assert!(add_duration(t0(), "P1M1Y", 1).is_none());
    }

    #[test]
    fn grace_period_keeps_access_and_reports_the_billing_issue() {
        let mut value = subscription_value("GPA.1", t0(), at(37));
        value["subscriptionState"] = json!(S_GRACE);
        let now = utc(2026, 10, 1, 13);
        let purchase = mapped(&from_value(value), now);
        assert_eq!(purchase.expires_date, Some(at(37)));
        assert_eq!(purchase.grace_period_expires_date, Some(at(37)));
        assert_eq!(purchase.billing_issues_detected_at, Some(now));
        assert_eq!(purchase.unsubscribe_detected_at, Some(now));
        assert_eq!(purchase.cancel_reason, None);
    }

    #[test]
    fn on_hold_ends_access_now() {
        let mut value = subscription_value("GPA.1", t0(), at(37));
        value["subscriptionState"] = json!(S_ON_HOLD);
        let now = at(37) + Duration::minutes(30);
        let purchase = mapped(&from_value(value), now);
        assert_eq!(purchase.expires_date, Some(at(37)));
        assert_eq!(purchase.billing_issues_detected_at, Some(now));
        assert_eq!(purchase.unsubscribe_detected_at, Some(now));
        assert_eq!(purchase.grace_period_expires_date, None);
    }

    #[test]
    fn a_pause_carries_its_auto_resume_date_and_ends_access() {
        let mut value = subscription_value("GPA.1", t0(), at(30));
        value["subscriptionState"] = json!(S_PAUSED);
        value["pausedStateContext"] = json!({"autoResumeTime": stamp(at(61))});
        let now = at(30) + Duration::minutes(1);
        let purchase = mapped(&from_value(value), now);
        assert_eq!(purchase.expires_date, Some(at(30)));
        assert_eq!(purchase.auto_resume_date, Some(at(61)));
    }

    #[test]
    fn a_user_cancellation_keeps_the_cancel_time_and_the_survey_answer() {
        let mut value = subscription_value("GPA.1", t0(), at(30));
        value["subscriptionState"] = json!(S_CANCELED);
        value["lineItems"][0]["autoRenewingPlan"]["autoRenewEnabled"] = json!(false);
        value["canceledStateContext"] = json!({
            "userInitiatedCancellation": {
                "cancelTime": stamp(at(4)),
                "cancelSurveyResult": {"reason": "CANCEL_SURVEY_REASON_COST_RELATED"}
            }
        });
        let purchase = mapped(&from_value(value), at(5));
        assert_eq!(purchase.unsubscribe_detected_at, Some(at(4)));
        assert_eq!(purchase.expires_date, Some(at(30)));
        // The customer turned renewal off: no store-side reason.
        assert_eq!(purchase.cancel_reason, None);
        assert_eq!(
            purchase.cancel_survey_reason,
            Reported::Present("CANCEL_SURVEY_REASON_COST_RELATED".to_owned())
        );
    }

    #[test]
    fn a_cancellation_without_a_survey_leaves_the_stored_answer_alone() {
        let mut value = subscription_value("GPA.1", t0(), at(30));
        value["subscriptionState"] = json!(S_CANCELED);
        value["lineItems"][0]["autoRenewingPlan"]["autoRenewEnabled"] = json!(false);
        value["canceledStateContext"] =
            json!({"userInitiatedCancellation": {"cancelTime": stamp(at(4))}});
        let purchase = mapped(&from_value(value), at(5));
        assert_eq!(purchase.cancel_survey_reason, Reported::Unstated);

        // An active purchase says there is no answer: a restore clears a stored one.
        let purchase = mapped(&subscription("GPA.1", t0(), at(30)), at(6));
        assert_eq!(purchase.cancel_survey_reason, Reported::Absent);
    }

    #[test]
    fn a_developer_cancellation_is_developer_initiated() {
        let mut value = subscription_value("GPA.1", t0(), at(30));
        value["subscriptionState"] = json!(S_CANCELED);
        value["lineItems"][0]["autoRenewingPlan"]["autoRenewEnabled"] = json!(false);
        value["canceledStateContext"] = json!({"developerInitiatedCancellation": {}});
        let purchase = mapped(&from_value(value), at(5));
        assert_eq!(purchase.unsubscribe_detected_at, Some(at(5)));
        assert_eq!(
            purchase.cancel_reason,
            Some(SubscriptionCancelReason::DeveloperInitiated)
        );
    }

    #[test]
    fn a_system_cancellation_is_a_billing_error_or_a_price_increase() {
        let mut value = subscription_value("GPA.1", t0(), at(30));
        value["subscriptionState"] = json!(S_CANCELED);
        value["lineItems"][0]["autoRenewingPlan"]["autoRenewEnabled"] = json!(false);
        value["canceledStateContext"] = json!({"systemInitiatedCancellation": {}});
        let purchase = mapped(&from_value(value), at(5));
        assert_eq!(
            purchase.cancel_reason,
            Some(SubscriptionCancelReason::BillingError)
        );

        let mut value = subscription_value("GPA.1", t0(), at(30));
        value["subscriptionState"] = json!(S_CANCELED);
        value["lineItems"][0]["autoRenewingPlan"]["autoRenewEnabled"] = json!(false);
        value["lineItems"][0]["autoRenewingPlan"]["priceChangeDetails"] = json!({
            "priceChangeMode": "PRICE_INCREASE",
            "priceChangeState": "OUTSTANDING"
        });
        value["canceledStateContext"] = json!({"systemInitiatedCancellation": {}});
        let purchase = mapped(&from_value(value), at(5));
        assert_eq!(
            purchase.price_increase_status,
            Some(PriceIncreaseStatus::Pending)
        );
        assert_eq!(
            purchase.cancel_reason,
            Some(SubscriptionCancelReason::PriceIncrease)
        );
    }

    #[test]
    fn turning_auto_renew_off_is_an_unsubscribe_even_while_active() {
        let mut value = subscription_value("GPA.1", t0(), at(30));
        value["lineItems"][0]["autoRenewingPlan"]["autoRenewEnabled"] = json!(false);
        let purchase = mapped(&from_value(value), at(5));
        assert_eq!(purchase.unsubscribe_detected_at, Some(at(5)));
        assert_eq!(purchase.expires_date, Some(at(30)));
    }

    #[test]
    fn an_expiration_without_a_cancel_time_uses_the_expiry() {
        let mut value = subscription_value("GPA.1", t0(), at(2));
        value["subscriptionState"] = json!(S_EXPIRED);
        let purchase = mapped(&from_value(value), at(3));
        assert_eq!(purchase.unsubscribe_detected_at, Some(at(2)));
    }

    #[test]
    fn a_replacement_cancellation_is_not_a_customer_cancellation() {
        let mut value = subscription_value("GPA.1", t0(), at(30));
        value["subscriptionState"] = json!(S_EXPIRED);
        value["canceledStateContext"] = json!({"replacementCancellation": {}});
        let purchase = mapped(&from_value(value), at(5));
        assert_eq!(purchase.unsubscribe_detected_at, None);
        assert_eq!(purchase.cancel_reason, None);
    }

    #[test]
    fn the_device_price_wins_when_it_names_the_product() {
        let posted = Posted {
            product_id: Some("pro".to_owned()),
            price: Some(12.5),
            currency: Some("EUR".to_owned()),
        };
        let purchase = map_subscription(
            &subscription("GPA.1", t0(), at(30)),
            "tok",
            MapContext {
                catalog: &catalog(),
                now: t0(),
                posted: Some(&posted),
            },
        )
        .expect("maps");
        let price = purchase.price.expect("a price");
        assert_eq!(price.currency, "EUR");
        assert!((price.amount - 12.5).abs() < 1e-9);

        // The device posted a price for another product: the recurring price answers.
        let posted = Posted {
            product_id: Some("premium".to_owned()),
            price: Some(19.99),
            currency: Some("EUR".to_owned()),
        };
        let purchase = map_subscription(
            &subscription("GPA.1", t0(), at(30)),
            "tok",
            MapContext {
                catalog: &catalog(),
                now: t0(),
                posted: Some(&posted),
            },
        )
        .expect("maps");
        assert_usd(purchase.price.as_ref(), 9.99);
    }

    #[test]
    fn a_trial_price_keeps_the_posted_currency_at_zero() {
        let mut value = subscription_value("GPA.9", t0(), at(7));
        value["lineItems"][0]["offerDetails"]["offerId"] = json!("free-week");
        value["lineItems"][0]["offerDetails"]["offerTags"] = json!(["freetrial"]);
        let posted = Posted {
            product_id: Some("pro".to_owned()),
            price: Some(9.99),
            currency: Some("EUR".to_owned()),
        };
        let purchase = map_subscription(
            &from_value(value),
            "tok",
            MapContext {
                catalog: &catalog(),
                now: t0(),
                posted: Some(&posted),
            },
        )
        .expect("maps");
        let price = purchase.price.expect("a price");
        assert_eq!(price.currency, "EUR");
        assert_eq!(price.amount, 0.0);
    }

    #[test]
    fn a_deferred_replacement_names_the_next_product() {
        let mut value = subscription_value("GPA.1", t0(), at(30));
        value["lineItems"][0]["deferredItemReplacement"] = json!({"productId": "premium"});
        let purchase = mapped(&from_value(value), t0());
        assert_eq!(purchase.product_identifier, "pro");
        assert_eq!(purchase.auto_renew_product_id.as_deref(), Some("premium"));
    }

    #[test]
    fn a_subscription_without_line_items_is_an_error() {
        let mut value = subscription_value("GPA.1", t0(), at(30));
        value
            .as_object_mut()
            .expect("an object")
            .remove("lineItems");
        let result = map_subscription(
            &from_value(value),
            "tok",
            MapContext {
                catalog: &catalog(),
                now: t0(),
                posted: None,
            },
        );
        assert_eq!(result, Err(MapError::MissingLineItems));
    }

    #[test]
    fn a_recurring_price_without_a_currency_is_no_price() {
        let mut value = subscription_value("GPA.1", t0(), at(30));
        value["lineItems"][0]["autoRenewingPlan"]["recurringPrice"] = json!({"units": "9"});
        let purchase = mapped(&from_value(value), t0());
        assert_eq!(purchase.price, None);
    }

    #[test]
    fn price_increase_consent_follows_the_change_and_step_up_states() {
        let plan = |value| from_value::<AutoRenewingPlan>(value);
        assert_eq!(
            price_increase_of(Some(&plan(
                json!({"priceChangeDetails": {"priceChangeMode": "PRICE_INCREASE", "priceChangeState": "OUTSTANDING"}})
            ))),
            Some(PriceIncreaseStatus::Pending)
        );
        assert_eq!(
            price_increase_of(Some(&plan(
                json!({"priceChangeDetails": {"priceChangeMode": "PRICE_INCREASE", "priceChangeState": "CONFIRMED"}})
            ))),
            Some(PriceIncreaseStatus::Accepted)
        );
        assert_eq!(
            price_increase_of(Some(&plan(
                json!({"priceChangeDetails": {"priceChangeMode": "OPT_OUT_PRICE_INCREASE", "priceChangeState": "OUTSTANDING"}})
            ))),
            None
        );
        assert_eq!(
            price_increase_of(Some(&plan(
                json!({"priceStepUpConsentDetails": {"state": "PENDING"}})
            ))),
            Some(PriceIncreaseStatus::Pending)
        );
        assert_eq!(
            price_increase_of(Some(&plan(
                json!({"priceStepUpConsentDetails": {"state": "CONFIRMED"}})
            ))),
            Some(PriceIncreaseStatus::Accepted)
        );
        assert_eq!(
            price_increase_of(Some(&plan(
                json!({"priceStepUpConsentDetails": {"state": "COMPLETED"}})
            ))),
            None
        );
        assert_eq!(price_increase_of(None), None);
    }

    #[test]
    fn renewal_order_ids_are_recognised() {
        assert!(is_renewal_order(Some("GPA.1234-5678-9012-34567..0")));
        assert!(is_renewal_order(Some("GPA.1..12")));
        assert!(!is_renewal_order(Some("GPA.1234-5678-9012-34567")));
        assert!(!is_renewal_order(Some("GPA.1..")));
        assert!(!is_renewal_order(Some("GPA.1..x")));
        assert!(!is_renewal_order(None));
        assert_eq!(base_order_id("GPA.1..0"), "GPA.1");
        assert_eq!(base_order_id("GPA.1"), "GPA.1");
        assert_eq!(base_order_id("a...1"), "a.");
    }

    #[test]
    fn maps_a_consumable_one_time_purchase() {
        let mut value = product_value(Some("GPA.C1"), t0());
        value["purchaseType"] = json!(0);
        value["regionCode"] = json!("DE");
        let posted = Posted {
            product_id: Some("coins_100".to_owned()),
            price: Some(0.99),
            currency: Some("EUR".to_owned()),
        };
        let purchase = map_product(
            &product(value),
            "coins_100",
            "tok_coins",
            MapContext {
                catalog: &catalog(),
                now: t0(),
                posted: Some(&posted),
            },
        );
        assert_eq!(purchase.store, Store::PlayStore);
        assert_eq!(purchase.product_identifier, "coins_100");
        assert_eq!(purchase.store_transaction_id, "GPA.C1");
        assert!(purchase.is_sandbox);
        assert!(purchase.is_consumable);
        assert_eq!(purchase.purchase_date, t0());
        assert_eq!(purchase.refunded_at, None);
        let price = purchase.price.as_ref().expect("a price");
        assert_eq!(price.currency, "EUR");
        assert!((price.amount - 0.99).abs() < 1e-9);
        assert_eq!(purchase.country_code.as_deref(), Some("DE"));
        assert_eq!(purchase.kind(), PurchaseKind::NonSubscription);
    }

    #[test]
    fn maps_a_refunded_non_consumable_without_an_order_id() {
        let mut value = product_value(None, at(1));
        value["purchaseState"] = json!(1);
        let purchase = map_product(
            &product(value),
            "lifetime_unlock",
            "tok_life",
            MapContext {
                catalog: &catalog(),
                now: at(2),
                posted: None,
            },
        );
        assert_eq!(purchase.store_transaction_id, "tok_life");
        assert!(!purchase.is_consumable);
        assert_eq!(purchase.purchase_date, at(1));
        assert_eq!(purchase.refunded_at, Some(at(2)));
        assert_eq!(purchase.price, None);
        assert!(!purchase.is_sandbox);
    }

    #[test]
    fn acknowledgement_only_targets_pending_live_purchases() {
        assert!(needs_acknowledgement(&subscription("GPA.1", t0(), at(30))));
        let mut value = subscription_value("GPA.1", t0(), at(30));
        value["acknowledgementState"] = json!(ACKNOWLEDGEMENT_STATE_ACKNOWLEDGED);
        assert!(!needs_acknowledgement(&from_value(value)));
        let mut value = subscription_value("GPA.1", t0(), at(30));
        value["subscriptionState"] = json!(S_EXPIRED);
        assert!(!needs_acknowledgement(&from_value(value)));
        let mut value = subscription_value("GPA.1", t0(), at(30));
        value["subscriptionState"] = json!(S_PENDING);
        assert!(!needs_acknowledgement(&from_value(value)));
        let mut value = subscription_value("GPA.1", t0(), at(30));
        value
            .as_object_mut()
            .expect("an object")
            .remove("lineItems");
        assert!(!needs_acknowledgement(&from_value(value)));

        assert!(needs_product_acknowledgement(
            &product(product_value(Some("GPA.C1"), t0())),
            false
        ));
        assert!(!needs_product_acknowledgement(
            &product(product_value(Some("GPA.C1"), t0())),
            true
        ));
        let mut value = product_value(Some("GPA.C1"), t0());
        value["acknowledgementState"] = json!(1);
        assert!(!needs_product_acknowledgement(&product(value), false));
        let mut value = product_value(Some("GPA.C1"), t0());
        value["purchaseState"] = json!(1);
        assert!(!needs_product_acknowledgement(&product(value), false));
    }
}
