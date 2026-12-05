//! The Stripe API: object shapes, request builders, form encoding and error classification.
//!
//! Ported from `apps/server/src/stores/stripe/api.ts`, plus the web-billing and Cloud-billing calls
//! that live in `services/web/` and `services/billing/stripe.ts`. Every call is built here as a plain
//! [`StripeRequest`] and handed to a [`StripeTransport`], so the Worker (`worker::Fetch`), the
//! self-host binary (`reqwest`) and tests (a fake) differ only in that adapter.
//!
//! No API version is pinned for a developer's app: the account's default applies, the same version its
//! webhook payloads use, so both shapes before and after 2025-03-31 ("basil": period fields on
//! subscription items, invoice links under `parent`) are read. The platform billing client pins
//! [`BILLING_API_VERSION`] the way `services/billing/stripe.ts` does.
//!
//! Timeouts, redirects and the SSRF guard belong to the adapter, like `guardedFetch` in the
//! TypeScript: a transport error is classified transient.

use std::collections::BTreeMap;
use std::fmt;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The Stripe API root.
pub const STRIPE_API: &str = "https://api.stripe.com";
/// `connect.stripe.com`: OAuth token exchange, deauthorization and the hosted Connect pages.
pub const CONNECT_HOST: &str = "https://connect.stripe.com";
/// The API version FullRevenue Cloud's own billing client pins (`services/billing/stripe.ts`).
pub const BILLING_API_VERSION: &str = "2025-03-31.basil";
/// `Codes.INVALID_RECEIPT`: the token does not name a purchase this app owns.
pub const RC_INVALID_RECEIPT: u16 = 7103;
/// `Codes.STORE_PROBLEM`: Stripe, or our credentials, failed in a way the SDK should retry.
pub const RC_STORE_PROBLEM: u16 = 7101;
/// Connect's OAuth scope: FullRevenue writes products, prices, coupons and sessions.
pub const CONNECT_SCOPE: &str = "read_write";
/// The webhook path of a Stripe app's own endpoint.
pub const NOTIFICATION_PATH: &str = "/v1/notifications/stripe";
/// The platform's Connect webhook endpoint.
pub const CONNECT_NOTIFICATION_PATH: &str = "/v1/notifications/stripe-connect";

// ---- Expandable fields -------------------------------------------------------------------------

/// A field Stripe sends either as an id or as the expanded object (`Expandable<T>` in the
/// TypeScript). `null` is the surrounding `Option`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Expandable<T> {
    Id(String),
    Object(T),
}

/// Anything Stripe names by an `id`.
pub trait HasId {
    fn id(&self) -> &str;
}

impl<T> Expandable<T> {
    /// The expanded object, when Stripe sent one.
    pub fn object(&self) -> Option<&T> {
        match self {
            Self::Object(object) => Some(object),
            Self::Id(_) => None,
        }
    }
}

impl<T: HasId> Expandable<T> {
    /// `idOf` in the TypeScript: the id of an id or of an expanded object.
    pub fn id(&self) -> &str {
        match self {
            Self::Id(id) => id,
            Self::Object(object) => object.id(),
        }
    }
}

/// `idOf(value)`: the id an expandable field carries, or `None` for `null`.
pub fn id_of<T: HasId>(value: Option<&Expandable<T>>) -> Option<&str> {
    value.map(Expandable::id)
}

/// A `{ id }` reference (customer, invoice, product, payment intent, …).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StripeId {
    pub id: String,
}

impl HasId for StripeId {
    fn id(&self) -> &str {
        &self.id
    }
}

// ---- Prices and subscriptions ------------------------------------------------------------------

/// A price's per-currency amount (`currency_options[currency].unit_amount`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StripeCurrencyOption {
    pub unit_amount: Option<i64>,
}

/// A price's recurring settings.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StripeRecurring {
    pub interval: Option<String>,
    pub interval_count: Option<i64>,
    /// Web billing adds a trial to the price it creates.
    pub trial_period_days: Option<i64>,
}

/// A Stripe price (`https://docs.stripe.com/api/prices/object`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StripePrice {
    pub id: String,
    pub product: Option<Expandable<StripeId>>,
    pub unit_amount: Option<i64>,
    pub currency: Option<String>,
    pub currency_options: Option<BTreeMap<String, StripeCurrencyOption>>,
    pub recurring: Option<StripeRecurring>,
    #[serde(rename = "type")]
    pub price_type: Option<String>,
    pub active: Option<bool>,
}

impl HasId for StripePrice {
    fn id(&self) -> &str {
        &self.id
    }
}

/// One item of a subscription.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StripeSubscriptionItem {
    pub id: Option<String>,
    #[serde(default)]
    pub price: StripePrice,
    pub quantity: Option<i64>,
    pub current_period_start: Option<i64>,
    pub current_period_end: Option<i64>,
}

/// `items` of a subscription: `{ data: [...] }`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StripeSubscriptionItems {
    #[serde(default)]
    pub data: Vec<StripeSubscriptionItem>,
}

/// What Stripe says when a subscription was canceled.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StripeCancellationDetails {
    pub reason: Option<String>,
}

/// A scheduled collection pause.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StripePauseCollection {
    pub behavior: Option<String>,
    pub resumes_at: Option<i64>,
}

/// A Stripe subscription (`https://docs.stripe.com/api/subscriptions/object`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StripeSubscription {
    pub id: String,
    /// `active`, `trialing`, `past_due`, `unpaid`, `canceled`, `paused`, `incomplete`, …
    pub status: String,
    #[serde(default)]
    pub livemode: bool,
    pub customer: Option<Expandable<StripeId>>,
    pub created: Option<i64>,
    pub start_date: Option<i64>,
    /// Before API 2025-03-31; the item carries the period after.
    pub current_period_start: Option<i64>,
    pub current_period_end: Option<i64>,
    pub trial_start: Option<i64>,
    pub trial_end: Option<i64>,
    #[serde(default)]
    pub cancel_at_period_end: bool,
    pub cancel_at: Option<i64>,
    pub canceled_at: Option<i64>,
    pub ended_at: Option<i64>,
    pub cancellation_details: Option<StripeCancellationDetails>,
    pub pause_collection: Option<StripePauseCollection>,
    #[serde(default)]
    pub items: StripeSubscriptionItems,
    pub latest_invoice: Option<Expandable<StripeInvoice>>,
    pub metadata: Option<BTreeMap<String, String>>,
    pub currency: Option<String>,
}

impl HasId for StripeSubscription {
    fn id(&self) -> &str {
        &self.id
    }
}

// ---- Invoices ----------------------------------------------------------------------------------

/// One entry of `total_taxes` (API 2025-03-31 and later).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StripeTaxAmount {
    pub amount: Option<i64>,
}

/// An invoice's customer address.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StripeAddress {
    pub country: Option<String>,
}

/// `parent.subscription_details` (API 2025-03-31 and later).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StripeSubscriptionDetails {
    pub subscription: Option<Expandable<StripeId>>,
}

/// `parent` of an invoice.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StripeInvoiceParent {
    pub subscription_details: Option<StripeSubscriptionDetails>,
}

/// A coupon reference.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StripeCouponRef {
    pub id: String,
}

impl HasId for StripeCouponRef {
    fn id(&self) -> &str {
        &self.id
    }
}

/// A promotion code reference on a discount.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StripePromotionCodeRef {
    pub id: String,
}

impl HasId for StripePromotionCodeRef {
    fn id(&self) -> &str {
        &self.id
    }
}

/// `source` of an old-style discount (before `promotion_code`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StripeDiscountSource {
    pub coupon: Option<Expandable<StripeCouponRef>>,
}

/// One discount on an invoice: `promotion_code` is set when the customer redeemed a code (expand
/// `latest_invoice.discounts`). Older API versions put the coupon under `source.coupon`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StripeDiscount {
    pub id: Option<String>,
    pub promotion_code: Option<Expandable<StripePromotionCodeRef>>,
    pub coupon: Option<StripeCouponRef>,
    pub source: Option<StripeDiscountSource>,
}

/// One entry of `total_discount_amounts`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StripeDiscountAmount {
    #[serde(default)]
    pub amount: i64,
    pub discount: Option<Expandable<StripeId>>,
}

/// A Stripe invoice (`https://docs.stripe.com/api/invoices/object`), the fields FullRevenue reads.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StripeInvoice {
    pub id: String,
    pub status: Option<String>,
    pub paid: Option<bool>,
    pub amount_paid: Option<i64>,
    pub amount_due: Option<i64>,
    pub total: Option<i64>,
    pub currency: Option<String>,
    /// Tax charged before API 2025-03-31.
    pub tax: Option<i64>,
    /// Tax charged on API versions from 2025-03-31.
    pub total_taxes: Option<Vec<StripeTaxAmount>>,
    pub total_excluding_tax: Option<i64>,
    pub billing_reason: Option<String>,
    /// Before API 2025-03-31.
    pub subscription: Option<Expandable<StripeId>>,
    /// API 2025-03-31 and later.
    pub parent: Option<StripeInvoiceParent>,
    pub period_start: Option<i64>,
    pub period_end: Option<i64>,
    pub next_payment_attempt: Option<i64>,
    pub customer_address: Option<StripeAddress>,
    pub status_transitions: Option<StripeInvoiceStatusTransitions>,
    pub livemode: Option<bool>,
    pub discounts: Option<Vec<Expandable<StripeDiscount>>>,
    pub total_discount_amounts: Option<Vec<StripeDiscountAmount>>,
}

impl HasId for StripeInvoice {
    fn id(&self) -> &str {
        &self.id
    }
}

/// `status_transitions` of an invoice.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StripeInvoiceStatusTransitions {
    pub paid_at: Option<i64>,
}

// ---- Checkout Sessions -------------------------------------------------------------------------

/// One line item of a Checkout Session (`?expand[]=line_items`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StripeLineItem {
    pub id: Option<String>,
    pub price: Option<StripePrice>,
    pub quantity: Option<i64>,
    pub amount_total: Option<i64>,
    pub amount_tax: Option<i64>,
    pub currency: Option<String>,
    pub description: Option<String>,
}

/// `line_items` of a Checkout Session.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StripeLineItems {
    #[serde(default)]
    pub data: Vec<StripeLineItem>,
}

/// The buyer's details on a Checkout Session.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StripeCustomerDetails {
    pub address: Option<StripeAddress>,
    pub email: Option<String>,
    pub name: Option<String>,
}

/// A Stripe Checkout Session (`https://docs.stripe.com/api/checkout/sessions/object`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StripeCheckoutSession {
    pub id: String,
    /// `payment`, `subscription` or `setup`.
    pub mode: String,
    pub status: Option<String>,
    pub payment_status: Option<String>,
    #[serde(default)]
    pub livemode: bool,
    pub customer: Option<Expandable<StripeId>>,
    pub subscription: Option<Expandable<StripeSubscription>>,
    pub payment_intent: Option<Expandable<StripeId>>,
    pub client_reference_id: Option<String>,
    pub metadata: Option<BTreeMap<String, String>>,
    pub created: Option<i64>,
    pub currency: Option<String>,
    pub amount_total: Option<i64>,
    pub customer_details: Option<StripeCustomerDetails>,
    pub line_items: Option<StripeLineItems>,
    pub url: Option<String>,
}

impl HasId for StripeCheckoutSession {
    fn id(&self) -> &str {
        &self.id
    }
}

// ---- Charges and refunds -----------------------------------------------------------------------

/// One refund inside a charge.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StripeRefundEntry {
    pub id: Option<String>,
    pub amount: Option<i64>,
    pub created: Option<i64>,
    pub status: Option<String>,
}

/// `refunds` of a charge.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StripeRefunds {
    #[serde(default)]
    pub data: Vec<StripeRefundEntry>,
}

/// A Stripe charge (`https://docs.stripe.com/api/charges/object`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StripeCharge {
    pub id: String,
    #[serde(default)]
    pub amount: i64,
    #[serde(default)]
    pub amount_refunded: i64,
    #[serde(default)]
    pub refunded: bool,
    pub currency: Option<String>,
    pub created: Option<i64>,
    pub livemode: Option<bool>,
    pub invoice: Option<Expandable<StripeId>>,
    pub payment_intent: Option<Expandable<StripeId>>,
    pub refunds: Option<StripeRefunds>,
}

impl HasId for StripeCharge {
    fn id(&self) -> &str {
        &self.id
    }
}

/// A refund created through `/v1/refunds`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StripeRefund {
    pub id: String,
    pub status: Option<String>,
    pub amount: Option<i64>,
    pub currency: Option<String>,
    pub charge: Option<Expandable<StripeId>>,
    pub payment_intent: Option<Expandable<StripeId>>,
}

impl HasId for StripeRefund {
    fn id(&self) -> &str {
        &self.id
    }
}

// ---- Events ------------------------------------------------------------------------------------

/// `data` of an event.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StripeEventData {
    #[serde(default)]
    pub object: Value,
    pub previous_attributes: Option<Value>,
}

/// A Stripe event (`https://docs.stripe.com/api/events/object`). `account` is set on Connect events.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StripeEvent {
    pub id: String,
    #[serde(rename = "type")]
    pub event_type: String,
    pub created: Option<i64>,
    pub livemode: Option<bool>,
    pub api_version: Option<String>,
    pub account: Option<String>,
    #[serde(default)]
    pub data: StripeEventData,
}

impl HasId for StripeEvent {
    fn id(&self) -> &str {
        &self.id
    }
}

// ---- Web billing and platform billing objects --------------------------------------------------

/// A Stripe customer.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StripeCustomer {
    pub id: String,
    pub email: Option<String>,
    pub name: Option<String>,
    pub livemode: Option<bool>,
}

impl HasId for StripeCustomer {
    fn id(&self) -> &str {
        &self.id
    }
}

/// A Billing Portal session.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StripePortalSession {
    pub id: String,
    pub url: String,
}

/// A coupon (`https://docs.stripe.com/api/coupons/object`): the fields web billing writes and reads.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StripeCoupon {
    pub id: String,
    pub percent_off: Option<f64>,
    pub amount_off: Option<i64>,
    pub currency: Option<String>,
    pub duration: Option<String>,
    pub duration_in_months: Option<i64>,
    pub valid: Option<bool>,
}

impl HasId for StripeCoupon {
    fn id(&self) -> &str {
        &self.id
    }
}

/// A promotion code (`https://docs.stripe.com/api/promotion_codes/object`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StripePromotionCode {
    pub id: String,
    pub code: Option<String>,
    pub active: Option<bool>,
}

impl HasId for StripePromotionCode {
    fn id(&self) -> &str {
        &self.id
    }
}

/// A product created for a web product.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StripeProduct {
    pub id: String,
    pub name: Option<String>,
    pub active: Option<bool>,
}

impl HasId for StripeProduct {
    fn id(&self) -> &str {
        &self.id
    }
}

/// A Billing Meter event's answer.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StripeMeterEvent {
    pub identifier: Option<String>,
    pub livemode: Option<bool>,
}

/// A connected account (`/v1/accounts`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StripeAccount {
    pub id: String,
    pub charges_enabled: Option<bool>,
    pub details_submitted: Option<bool>,
    pub email: Option<String>,
    pub country: Option<String>,
}

impl HasId for StripeAccount {
    fn id(&self) -> &str {
        &self.id
    }
}

/// An Account Link (onboarding).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StripeAccountLink {
    pub url: String,
}

/// The answer of a Connect OAuth token exchange.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", default)]
pub struct StripeConnectToken {
    pub access_token: Option<String>,
    pub refresh_token: Option<String>,
    pub stripe_user_id: Option<String>,
    pub scope: Option<String>,
    pub livemode: Option<bool>,
    #[serde(rename = "token_type")]
    pub token_type: Option<String>,
}

/// One page of a Stripe list endpoint.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StripeList<T> {
    #[serde(default)]
    pub data: Vec<T>,
    #[serde(default)]
    pub has_more: bool,
}

// ---- Errors ------------------------------------------------------------------------------------

/// What went wrong, in the vocabulary the receipt and notification paths need.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StripeErrorKind {
    /// Stripe does not know the object (deleted, or the other mode).
    NotFound,
    /// The request can never succeed as sent (bad id, invalid parameter).
    Invalid,
    /// The API key (or the connected account) is wrong: the developer must fix it.
    Credentials,
    /// Stripe is down, slow or rate-limited: retrying can succeed.
    Transient,
}

/// A failed Stripe call.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct StripeApiError {
    pub kind: StripeErrorKind,
    pub message: String,
    /// The HTTP status, 0 when the request never got an answer.
    pub status: u16,
    /// Stripe's `error.code`, when it sent one.
    pub code: Option<String>,
}

impl StripeApiError {
    pub fn new(kind: StripeErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
            status: 0,
            code: None,
        }
    }

    pub fn with_status(mut self, status: u16) -> Self {
        self.status = status;
        self
    }

    pub fn with_code(mut self, code: Option<String>) -> Self {
        self.code = code;
        self
    }

    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new(StripeErrorKind::NotFound, message)
    }

    pub fn invalid(message: impl Into<String>) -> Self {
        Self::new(StripeErrorKind::Invalid, message)
    }

    pub fn credentials(message: impl Into<String>) -> Self {
        Self::new(StripeErrorKind::Credentials, message)
    }

    pub fn transient(message: impl Into<String>) -> Self {
        Self::new(StripeErrorKind::Transient, message)
    }

    /// How the SDK-facing endpoint answers (`toRCError`): never a 4xx or a 5xx that hides a
    /// temporary failure, exactly like the TypeScript.
    pub fn rc_answer(&self) -> RcAnswer {
        match self.kind {
            StripeErrorKind::NotFound | StripeErrorKind::Invalid => RcAnswer {
                status: 400,
                code: RC_INVALID_RECEIPT,
                message: format!("Stripe: {}", self.message),
            },
            StripeErrorKind::Credentials => RcAnswer {
                status: 500,
                code: RC_STORE_PROBLEM,
                message: format!("Stripe credentials problem: {}", self.message),
            },
            StripeErrorKind::Transient => RcAnswer {
                status: 503,
                code: RC_STORE_PROBLEM,
                message: format!(
                    "Stripe is temporarily unavailable: {}. Try again later.",
                    self.message
                ),
            },
        }
    }
}

/// The SDK-facing answer of a failed call (`RCError` in the TypeScript).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RcAnswer {
    pub status: u16,
    pub code: u16,
    pub message: String,
}

/// `idOf` for a JSON `Value` that may be an id, an object or null.
pub fn json_id(value: Option<&Value>) -> Option<String> {
    match value {
        Some(Value::String(id)) => Some(id.clone()),
        Some(Value::Object(map)) => map.get("id").and_then(Value::as_str).map(str::to_owned),
        _ => None,
    }
}

/// The `error` object of a failed response, as an error. `404` with Stripe's cross-mode message ("a
/// similar object exists in live mode, but a test mode key was used") is a credentials problem, not
/// a bad receipt.
pub fn classify_error(status: u16, body: &Value) -> StripeApiError {
    let error = body.get("error").unwrap_or(&Value::Null);
    let code = error.get("code").and_then(Value::as_str).map(str::to_owned);
    let message = error
        .get("message")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .unwrap_or_else(|| format!("Stripe answered {status}"));
    if status == 404
        && let Some(mode) = other_mode(&message)
    {
        let key = if mode == "live" { "test" } else { "live" };
        return StripeApiError::credentials(format!(
            "This purchase is in {mode} mode, but the app's Stripe key is a {key} mode key. Use a {mode} mode key for this app. Stripe said: {message}"
        ))
        .with_status(status)
        .with_code(code);
    }
    let kind = match status {
        404 => StripeErrorKind::NotFound,
        401 | 403 => StripeErrorKind::Credentials,
        400 | 402 => StripeErrorKind::Invalid,
        _ => StripeErrorKind::Transient,
    };
    StripeApiError {
        kind,
        message,
        status,
        code,
    }
}

/// `"live"` or `"test"` when Stripe's message says the object lives in that mode.
fn other_mode(message: &str) -> Option<&'static str> {
    let lower = message.to_ascii_lowercase();
    let marker = "a similar object exists in ";
    let start = lower.find(marker)? + marker.len();
    let rest = &lower[start..];
    if rest.starts_with("live mode") {
        Some("live")
    } else if rest.starts_with("test mode") {
        Some("test")
    } else {
        None
    }
}

// ---- Credentials -------------------------------------------------------------------------------

/// `stripeKeyOf`: the saved restricted key, trimmed, or `None`.
pub fn stripe_key_of(credentials: &Value) -> Option<String> {
    credentials
        .get("stripe_secret_key")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|key| !key.is_empty())
        .map(str::to_owned)
}

/// Test-mode keys (and the keys of Stripe sandboxes) start with `rk_test_` or `sk_test_`.
pub fn is_test_key(key: &str) -> bool {
    key.starts_with("rk_test_") || key.starts_with("sk_test_")
}

/// `stripeConnected`: the app uses the platform's Connect key, not a restricted key of its own.
pub fn is_connected(credentials: &Value) -> bool {
    credentials.get("stripe_connected") == Some(&Value::Bool(true))
}

/// The error a call must raise when no key is available (the TypeScript's `RCError`).
pub fn missing_key_message(credentials: &Value) -> String {
    if is_connected(credentials) {
        "This app is connected with Stripe Connect, but this server has no Stripe Connect platform key for the connection's mode (FULLREVENUE_STRIPE_CONNECT_SECRET_KEY).".to_owned()
    } else {
        "This Stripe app has no API key yet. Add a restricted key in the app's settings.".to_owned()
    }
}

// ---- Requests ----------------------------------------------------------------------------------

/// The HTTP method of a Stripe call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StripeMethod {
    Get,
    Post,
    Delete,
}

impl StripeMethod {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Post => "POST",
            Self::Delete => "DELETE",
        }
    }
}

/// One Stripe call, fully shaped, for a [`StripeTransport`] to send.
#[derive(Clone, PartialEq, Eq)]
pub struct StripeRequest {
    pub method: StripeMethod,
    pub url: String,
    /// The key: the app's restricted key, or the platform key acting on a connected account.
    pub secret_key: String,
    /// `Stripe-Account` for Connect calls on a connected account.
    pub account: Option<String>,
    pub idempotency_key: Option<String>,
    /// `Stripe-Version`, when the caller pins one (platform billing does).
    pub api_version: Option<String>,
    /// The form-encoded body. `None` sends no body (GET and DELETE).
    pub body: Option<String>,
}

impl fmt::Debug for StripeRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("StripeRequest")
            .field("method", &self.method)
            .field("url", &self.url)
            .field("secret_key", &"<redacted>")
            .field("account", &self.account)
            .field("idempotency_key", &self.idempotency_key)
            .field("api_version", &self.api_version)
            .field("body", &self.body)
            .finish()
    }
}

impl StripeRequest {
    /// The headers a transport must send, in addition to whatever its runtime sets.
    pub fn headers(&self) -> Vec<(String, String)> {
        let mut headers = vec![
            (
                "authorization".to_owned(),
                format!("Bearer {}", self.secret_key),
            ),
            ("accept".to_owned(), "application/json".to_owned()),
        ];
        if self.body.is_some() {
            headers.push((
                "content-type".to_owned(),
                "application/x-www-form-urlencoded".to_owned(),
            ));
        }
        if let Some(key) = &self.idempotency_key {
            headers.push(("idempotency-key".to_owned(), key.clone()));
        }
        if let Some(account) = &self.account {
            headers.push(("stripe-account".to_owned(), account.clone()));
        }
        if let Some(version) = &self.api_version {
            headers.push(("stripe-version".to_owned(), version.clone()));
        }
        headers
    }
}

/// The HTTP answer, body as text (Stripe always answers JSON, or nothing).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StripeResponse {
    pub status: u16,
    pub body: String,
}

impl StripeResponse {
    pub fn json(status: u16, body: impl Into<String>) -> Self {
        Self {
            status,
            body: body.into(),
        }
    }

    pub fn empty(status: u16) -> Self {
        Self {
            status,
            body: String::new(),
        }
    }

    /// The body as JSON, `None` when it is empty or not JSON (`res.json().catch(() => ({}))`).
    pub fn json_value(&self) -> Option<Value> {
        if self.body.trim().is_empty() {
            return None;
        }
        serde_json::from_str(&self.body).ok()
    }

    /// The body decoded as `T`; `None` when it does not parse.
    pub fn parse<T: DeserializeOwned>(&self) -> Option<T> {
        serde_json::from_str(&self.body).ok()
    }
}

/// The network seam: the Worker adapts `worker::Fetch`, the self-host binary `reqwest`, and tests a
/// fake. A transport error is a message; it is classified transient, like a network failure or a
/// timeout in the TypeScript client.
pub trait StripeTransport {
    fn send(
        &self,
        request: StripeRequest,
    ) -> impl std::future::Future<Output = Result<StripeResponse, String>>;
}

/// The key and connected account every call is scoped to.
#[derive(Debug, Clone, Copy)]
pub struct StripeAuth<'a> {
    pub secret_key: &'a str,
    pub account_id: Option<&'a str>,
}

impl<'a> StripeAuth<'a> {
    pub fn new(secret_key: &'a str) -> Self {
        Self {
            secret_key,
            account_id: None,
        }
    }

    pub fn with_account(secret_key: &'a str, account_id: Option<&'a str>) -> Self {
        Self {
            secret_key,
            account_id: account_id
                .map(str::trim)
                .filter(|account| account.starts_with("acct_")),
        }
    }
}

/// `encodeURIComponent` (JS): every byte except `A-Z a-z 0-9 - _ . ! ~ * ' ( )` is percent-encoded,
/// upper-case hex, UTF-8 for everything above ASCII.
pub fn encode_uri_component(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z'
            | b'a'..=b'z'
            | b'0'..=b'9'
            | b'-'
            | b'_'
            | b'.'
            | b'!'
            | b'~'
            | b'*'
            | b'\''
            | b'('
            | b')' => out.push(byte as char),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// `URLSearchParams` encoding: space as `+`, only `A-Z a-z 0-9 * - . _` left alone.
fn form_encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'*' | b'-' | b'.' | b'_' => {
                out.push(byte as char);
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// Stripe's form encoding: nested objects and arrays become bracketed keys
/// (`metadata[app_user_id]`, `line_items[0][price]`); null and undefined are left out; booleans are
/// "true"/"false". Object keys are written in sorted order (Rust's map), which Stripe does not care
/// about. <https://docs.stripe.com/api/request-body-encoding>
pub fn stripe_form(params: &Value) -> String {
    let mut out = String::new();
    walk_form("", params, &mut out);
    out
}

fn walk_form(prefix: &str, value: &Value, out: &mut String) {
    match value {
        Value::Null => {}
        Value::Array(items) => {
            for (index, item) in items.iter().enumerate() {
                walk_form(&format!("{prefix}[{index}]"), item, out);
            }
        }
        Value::Object(map) => {
            for (key, item) in map {
                let key = if prefix.is_empty() {
                    key.clone()
                } else {
                    format!("{prefix}[{key}]")
                };
                walk_form(&key, item, out);
            }
        }
        Value::String(text) => push_pair(out, prefix, text),
        Value::Bool(flag) => push_pair(out, prefix, if *flag { "true" } else { "false" }),
        Value::Number(number) => push_pair(out, prefix, &number.to_string()),
    }
}

fn push_pair(out: &mut String, key: &str, value: &str) {
    if !out.is_empty() {
        out.push('&');
    }
    out.push_str(&form_encode(key));
    out.push('=');
    out.push_str(&form_encode(value));
}

fn query(pairs: &[(&str, String)]) -> String {
    pairs
        .iter()
        .map(|(key, value)| format!("{}={}", form_encode(key), form_encode(value)))
        .collect::<Vec<_>>()
        .join("&")
}

/// The full URL of an API call: `<root><path>?<query>`.
pub fn api_url(path: &str, pairs: &[(&str, String)]) -> String {
    let query = query(pairs);
    if query.is_empty() {
        format!("{STRIPE_API}{path}")
    } else {
        format!("{STRIPE_API}{path}?{query}")
    }
}

fn base(auth: StripeAuth<'_>, method: StripeMethod, path: &str) -> StripeRequest {
    StripeRequest {
        method,
        url: format!("{STRIPE_API}{path}"),
        secret_key: auth.secret_key.to_owned(),
        account: auth.account_id.map(str::to_owned),
        idempotency_key: None,
        api_version: None,
        body: None,
    }
}

fn with_query(mut request: StripeRequest, pairs: &[(&str, String)]) -> StripeRequest {
    let query = query(pairs);
    if !query.is_empty() {
        request.url.push('?');
        request.url.push_str(&query);
    }
    request
}

fn with_form(mut request: StripeRequest, params: &Value) -> StripeRequest {
    request.body = Some(stripe_form(params));
    request
}

/// GET a path with arbitrary query values; array values repeat (`expand[]=a&expand[]=b`).
pub fn get_request(auth: StripeAuth<'_>, path: &str, params: &[(&str, &[&str])]) -> StripeRequest {
    let pairs = params
        .iter()
        .flat_map(|(key, values)| {
            values
                .iter()
                .map(move |value| (*key, (*value).to_owned()))
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    with_query(base(auth, StripeMethod::Get, path), &pairs)
}

/// POST a form body, with an idempotency key when the caller has one.
pub fn post_request(
    auth: StripeAuth<'_>,
    path: &str,
    params: &Value,
    idempotency_key: Option<&str>,
) -> StripeRequest {
    StripeRequest {
        idempotency_key: idempotency_key.map(str::to_owned),
        ..with_form(base(auth, StripeMethod::Post, path), params)
    }
}

/// DELETE a path.
pub fn delete_request(auth: StripeAuth<'_>, path: &str) -> StripeRequest {
    base(auth, StripeMethod::Delete, path)
}

// ---- Store reads -------------------------------------------------------------------------------

/// `client.subscription`: the latest invoice and its discounts, and every price's currency options.
pub fn subscription_request(auth: StripeAuth<'_>, id: &str) -> StripeRequest {
    get_request(
        auth,
        &format!("/v1/subscriptions/{}", encode_uri_component(id)),
        &[(
            "expand[]",
            &[
                "latest_invoice",
                "latest_invoice.discounts",
                "items.data.price.currency_options",
            ],
        )],
    )
}

/// `client.checkoutSession`: its line items.
pub fn checkout_session_request(auth: StripeAuth<'_>, id: &str) -> StripeRequest {
    get_request(
        auth,
        &format!("/v1/checkout/sessions/{}", encode_uri_component(id)),
        &[("expand[]", &["line_items"])],
    )
}

/// `client.invoice`.
pub fn invoice_request(auth: StripeAuth<'_>, id: &str) -> StripeRequest {
    get_request(
        auth,
        &format!("/v1/invoices/{}", encode_uri_component(id)),
        &[],
    )
}

/// The invoice a PaymentIntent paid (API 2025-03-31 and later: charges no longer name their invoice).
pub fn invoice_for_payment_intent_request(
    auth: StripeAuth<'_>,
    payment_intent: &str,
) -> StripeRequest {
    get_request(
        auth,
        "/v1/invoice_payments",
        &[
            ("payment[type]", &["payment_intent"]),
            ("payment[payment_intent]", &[payment_intent]),
            ("limit", &["1"]),
        ],
    )
}

/// `client.customer`.
pub fn customer_request(auth: StripeAuth<'_>, id: &str) -> StripeRequest {
    get_request(
        auth,
        &format!("/v1/customers/{}", encode_uri_component(id)),
        &[],
    )
}

/// A list endpoint's first page (`limit=100` and the caller's filters). Pagination is the adapter's
/// loop on `starting_after`.
pub fn list_request(auth: StripeAuth<'_>, path: &str, params: &[(&str, &[&str])]) -> StripeRequest {
    let mut all: Vec<(&str, Vec<&str>)> = params
        .iter()
        .map(|(key, values)| (*key, values.to_vec()))
        .collect();
    all.push(("limit", vec!["100"]));
    let pairs = all
        .iter()
        .flat_map(|(key, values)| {
            values
                .iter()
                .map(move |value| (*key, (*value).to_owned()))
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    with_query(base(auth, StripeMethod::Get, path), &pairs)
}

/// Every subscription of a customer, in any status (platform billing follows Stripe, not events).
pub fn list_subscriptions_request(
    auth: StripeAuth<'_>,
    customer: &str,
    starting_after: Option<&str>,
) -> StripeRequest {
    let mut params: Vec<(&str, Vec<&str>)> =
        vec![("customer", vec![customer]), ("status", vec!["all"])];
    if let Some(after) = starting_after {
        params.push(("starting_after", vec![after]));
    }
    let params = params
        .iter()
        .map(|(key, values)| (*key, values.as_slice()))
        .collect::<Vec<_>>();
    list_request(auth, "/v1/subscriptions", &params)
}

/// The open Checkout Sessions of a customer.
pub fn list_open_checkout_sessions_request(auth: StripeAuth<'_>, customer: &str) -> StripeRequest {
    list_request(
        auth,
        "/v1/checkout/sessions",
        &[("customer", &[customer]), ("status", &["open"])],
    )
}

// ---- Store and web writes ----------------------------------------------------------------------

/// A Checkout Session (web checkout or platform billing). `params` is Stripe's form body as JSON.
pub fn create_checkout_session_request(
    auth: StripeAuth<'_>,
    params: &Value,
    idempotency_key: Option<&str>,
) -> StripeRequest {
    post_request(auth, "/v1/checkout/sessions", params, idempotency_key)
}

/// Expires an open Checkout Session (`POST /v1/checkout/sessions/{id}/expire`).
pub fn expire_checkout_session_request(auth: StripeAuth<'_>, id: &str) -> StripeRequest {
    post_request(
        auth,
        &format!("/v1/checkout/sessions/{}/expire", encode_uri_component(id)),
        &Value::Object(serde_json::Map::new()),
        None,
    )
}

/// Creates a customer (platform billing).
pub fn create_customer_request(
    auth: StripeAuth<'_>,
    params: &Value,
    idempotency_key: Option<&str>,
) -> StripeRequest {
    post_request(auth, "/v1/customers", params, idempotency_key)
}

/// Creates a Billing Portal session.
pub fn create_portal_session_request(auth: StripeAuth<'_>, params: &Value) -> StripeRequest {
    post_request(auth, "/v1/billing_portal/sessions", params, None)
}

/// Creates a coupon (`POST /v1/coupons`).
pub fn create_coupon_request(
    auth: StripeAuth<'_>,
    params: &Value,
    idempotency_key: Option<&str>,
) -> StripeRequest {
    post_request(auth, "/v1/coupons", params, idempotency_key)
}

/// Deletes a coupon (`DELETE /v1/coupons/{id}`).
pub fn delete_coupon_request(auth: StripeAuth<'_>, id: &str) -> StripeRequest {
    delete_request(auth, &format!("/v1/coupons/{}", encode_uri_component(id)))
}

/// Creates a promotion code (`POST /v1/promotion_codes`). Callers try [`promotion_code_params`]
/// with API 2025-09-30's `promotion` shape first, then the legacy `coupon` shape when Stripe says
/// `unknown parameter`.
pub fn create_promotion_code_request(
    auth: StripeAuth<'_>,
    params: &Value,
    idempotency_key: Option<&str>,
) -> StripeRequest {
    post_request(auth, "/v1/promotion_codes", params, idempotency_key)
}

/// Updates a promotion code (`POST /v1/promotion_codes/{id}`, to turn it on or off).
pub fn update_promotion_code_request(
    auth: StripeAuth<'_>,
    id: &str,
    active: bool,
) -> StripeRequest {
    post_request(
        auth,
        &format!("/v1/promotion_codes/{}", encode_uri_component(id)),
        &serde_json::json!({ "active": active }),
        None,
    )
}

/// Which shape a promotion code's coupon link uses: API 2025-09-30 ("clover") moved the coupon under
/// `promotion` and refuses `coupon`; older accounts refuse `promotion`. No API version is pinned, so
/// the caller tries one and then the other.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromotionTarget<'a> {
    /// API 2025-09-30 and later.
    Promotion(&'a str),
    /// Before API 2025-09-30.
    Coupon(&'a str),
}

/// A promotion code's body, in the shape the account's API version expects.
pub fn promotion_code_params(
    code: &str,
    active: bool,
    target: PromotionTarget<'_>,
    expires_at: Option<i64>,
    metadata: Option<&Value>,
) -> Value {
    let mut body = serde_json::json!({ "code": code, "active": active });
    match target {
        PromotionTarget::Promotion(coupon) => {
            body["promotion"] = serde_json::json!({ "type": "coupon", "coupon": coupon });
        }
        PromotionTarget::Coupon(coupon) => body["coupon"] = Value::String(coupon.to_owned()),
    }
    if let Some(expires_at) = expires_at {
        body["expires_at"] = Value::from(expires_at);
    }
    if let Some(metadata) = metadata {
        body["metadata"] = metadata.clone();
    }
    body
}

/// Creates a product (a web product).
pub fn create_product_request(
    auth: StripeAuth<'_>,
    params: &Value,
    idempotency_key: Option<&str>,
) -> StripeRequest {
    post_request(auth, "/v1/products", params, idempotency_key)
}

/// Creates a price (a web product's price).
pub fn create_price_request(
    auth: StripeAuth<'_>,
    params: &Value,
    idempotency_key: Option<&str>,
) -> StripeRequest {
    post_request(auth, "/v1/prices", params, idempotency_key)
}

/// Reads a price.
pub fn price_request(auth: StripeAuth<'_>, id: &str) -> StripeRequest {
    get_request(
        auth,
        &format!("/v1/prices/{}", encode_uri_component(id)),
        &[],
    )
}

/// Sends a Billing Meter event (the month's bill so far, in cents; the meter keeps the last value).
pub fn create_meter_event_request(
    auth: StripeAuth<'_>,
    event_name: &str,
    customer: &str,
    cents: i64,
    identifier: &str,
    timestamp: i64,
) -> StripeRequest {
    let params = serde_json::json!({
        "event_name": event_name,
        "payload": { "stripe_customer_id": customer, "value": cents.to_string() },
        "identifier": identifier,
        "timestamp": timestamp,
    });
    post_request(auth, "/v1/billing/meter_events", &params, None)
}

/// Creates a Billing Meter (Cloud billing's metered price's aggregation is "last").
pub fn create_meter_request(auth: StripeAuth<'_>, params: &Value) -> StripeRequest {
    post_request(auth, "/v1/billing/meters", params, None)
}

/// Cancels a subscription at once, without proration or a final invoice (a duplicate subscription).
/// Like `services/billing/stripe.ts`, a DELETE carries its parameters in the query string.
pub fn cancel_subscription_request(auth: StripeAuth<'_>, id: &str) -> StripeRequest {
    with_query(
        base(
            auth,
            StripeMethod::Delete,
            &format!("/v1/subscriptions/{}", encode_uri_component(id)),
        ),
        &[
            ("prorate", "false".to_owned()),
            ("invoice_now", "false".to_owned()),
        ],
    )
}

/// Creates a refund (`POST /v1/refunds`).
pub fn create_refund_request(
    auth: StripeAuth<'_>,
    params: &Value,
    idempotency_key: Option<&str>,
) -> StripeRequest {
    post_request(auth, "/v1/refunds", params, idempotency_key)
}

// ---- Connect -----------------------------------------------------------------------------------

/// Stripe's OAuth authorize URL for connecting an existing account.
pub fn connect_authorize_url(client_id: &str, state: &str, redirect_uri: &str) -> String {
    let query = query(&[
        ("response_type", "code".to_owned()),
        ("client_id", client_id.to_owned()),
        ("scope", CONNECT_SCOPE.to_owned()),
        ("state", state.to_owned()),
        ("redirect_uri", redirect_uri.to_owned()),
        ("stripe_landing", "login".to_owned()),
    ]);
    format!("{CONNECT_HOST}/oauth/authorize?{query}")
}

/// A form POST to `connect.stripe.com` with the platform's secret key (OAuth exchange and
/// deauthorization). The response's errors use `error_description` or a string `error`.
pub fn connect_post_request(secret_key: &str, path: &str, params: &Value) -> StripeRequest {
    StripeRequest {
        method: StripeMethod::Post,
        url: format!("{CONNECT_HOST}{path}"),
        secret_key: secret_key.to_owned(),
        account: None,
        idempotency_key: None,
        api_version: None,
        body: Some(stripe_form(params)),
    }
}

/// Exchanges an authorization code for the connected account's id.
pub fn connect_token_request(secret_key: &str, code: &str) -> StripeRequest {
    connect_post_request(
        secret_key,
        "/oauth/token",
        &serde_json::json!({ "grant_type": "authorization_code", "code": code }),
    )
}

/// Deauthorizes FullRevenue's application for a connected account.
pub fn connect_deauthorize_request(
    secret_key: &str,
    client_id: &str,
    account: &str,
) -> StripeRequest {
    connect_post_request(
        secret_key,
        "/oauth/deauthorize",
        &serde_json::json!({ "client_id": client_id, "stripe_user_id": account }),
    )
}

/// Reads a connected account's status with the platform key.
pub fn account_request(auth: StripeAuth<'_>, account: &str) -> StripeRequest {
    get_request(
        auth,
        &format!("/v1/accounts/{}", encode_uri_component(account)),
        &[],
    )
}

/// Creates a Standard account through the platform (Account Links onboarding).
pub fn create_account_request(
    auth: StripeAuth<'_>,
    params: &Value,
    idempotency_key: Option<&str>,
) -> StripeRequest {
    post_request(auth, "/v1/accounts", params, idempotency_key)
}

/// Creates an Account Link (onboarding or re-onboarding).
pub fn create_account_link_request(
    auth: StripeAuth<'_>,
    account: &str,
    return_url: &str,
    refresh_url: &str,
) -> StripeRequest {
    let params = serde_json::json!({
        "account": account,
        "type": "account_onboarding",
        "return_url": return_url,
        "refresh_url": refresh_url,
    });
    post_request(auth, "/v1/account_links", &params, None)
}
