//! Stripe subscriptions and Checkout Sessions → the verified purchase the pipeline stores.
//!
//! Ported from `apps/server/src/stores/stripe/map.ts`. The mapping is a pure function of the Stripe
//! objects, the catalog (product type) and the clock the caller passes: no I/O, no database, no
//! global state.
//!
//! What a snapshot cannot say — whether this period is new, what the stored chain knew — is decided
//! by [`crate::stripe::sync`].

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use fr_core::{OfferType, PeriodType, Price, Store, SubscriptionCancelReason};
use serde_json::Value;

use crate::stripe::api::{
    Expandable, RC_INVALID_RECEIPT, RC_STORE_PROBLEM, RcAnswer, StripeCheckoutSession,
    StripeInvoice, StripePrice, StripeSubscription, id_of,
};

/// The catalog facts Stripe cannot tell us (`Catalog` in the TypeScript).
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

/// Currencies Stripe counts in whole units (<https://docs.stripe.com/currencies#zero-decimal>).
const ZERO_DECIMAL: &[&str] = &[
    "bif", "clp", "djf", "gnf", "jpy", "kmf", "krw", "mga", "pyg", "rwf", "ugx", "vnd", "vuv",
    "xaf", "xof", "xpf",
];
/// Currencies Stripe counts in thousandths (<https://docs.stripe.com/currencies#three-decimal>).
const THREE_DECIMAL: &[&str] = &["bhd", "jod", "kwd", "omr", "tnd"];

/// `fromMinor`: an amount in Stripe's lowest denomination as a major-unit amount.
pub fn from_minor(amount: i64, currency: &str) -> f64 {
    let currency = currency.to_ascii_lowercase();
    if ZERO_DECIMAL.contains(&currency.as_str()) {
        amount as f64
    } else if THREE_DECIMAL.contains(&currency.as_str()) {
        amount as f64 / 1000.0
    } else {
        amount as f64 / 100.0
    }
}

fn sec(seconds: Option<i64>) -> Option<DateTime<Utc>> {
    seconds.and_then(|seconds| DateTime::from_timestamp(seconds, 0))
}

fn min_date(a: DateTime<Utc>, b: DateTime<Utc>) -> DateTime<Utc> {
    a.min(b)
}

/// What the chain looked like before (the stored row), for periods Stripe has started but not been
/// paid for.
#[derive(Debug, Clone, PartialEq)]
pub struct StoredPeriod {
    pub store_transaction_id: Option<String>,
    pub purchase_date: DateTime<Utc>,
    pub price: Option<Price>,
}

/// When a subscription is registered: its first paid invoice, or its first invoice (before payment).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum RegisterOn {
    /// `register_on` unset or `invoice_paid`: only paid invoices count.
    #[default]
    InvoicePaid,
    /// `register_on: invoice_created`: an open first invoice counts.
    InvoiceCreated,
}

impl RegisterOn {
    /// `registerOnOf`: the app's setting.
    pub fn of(credentials: &Value) -> Self {
        match credentials.get("register_on").and_then(Value::as_str) {
            Some("invoice_created") => Self::InvoiceCreated,
            _ => Self::InvoicePaid,
        }
    }
}

/// Why a Stripe object cannot be mapped, or must not be registered yet.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum MapError {
    #[error("The Stripe purchase has no price.")]
    NoPrice,
    #[error("The Stripe subscription has no items.")]
    NoItems,
    #[error("The Stripe subscription's first payment never completed (incomplete_expired).")]
    IncompleteExpired,
    #[error("The subscription's first invoice is not paid yet.")]
    FirstInvoiceUnpaid,
    #[error("The Checkout Session has no line items.")]
    NoLineItems,
    #[error("The Checkout Session expired without a purchase.")]
    CheckoutExpired,
    #[error("The Checkout Session is not completed yet.")]
    CheckoutNotCompleted,
    #[error("The Checkout Session's payment is not complete yet.")]
    CheckoutPaymentIncomplete,
    #[error("The Checkout Session has no subscription.")]
    CheckoutWithoutSubscription,
    #[error("A {0} Checkout Session is not a purchase.")]
    NotAPurchase(String),
    #[error("fetch_token must be a Stripe subscription id (sub_…) or Checkout Session id (cs_…).")]
    BadToken,
}

impl MapError {
    /// `StripeNotYetPaid`: the purchase may exist later, so the receipt endpoint answers 5xx and the
    /// backend posts it again.
    pub fn is_not_yet_paid(&self) -> bool {
        matches!(
            self,
            Self::FirstInvoiceUnpaid | Self::CheckoutNotCompleted | Self::CheckoutPaymentIncomplete
        )
    }

    /// The message the notification handler records for an invalid event.
    pub fn message(&self) -> String {
        self.to_string()
    }

    /// `stripeReceiptError`: a purchase that is not paid yet is a 5xx (the backend posts it again);
    /// anything that can never succeed is the SDK's invalid receipt.
    pub fn rc_answer(&self) -> RcAnswer {
        if self.is_not_yet_paid() {
            RcAnswer {
                status: 503,
                code: RC_STORE_PROBLEM,
                message: format!("{self} Post it again once Stripe reports the payment."),
            }
        } else {
            RcAnswer {
                status: 400,
                code: RC_INVALID_RECEIPT,
                message: format!("Stripe: {self}"),
            }
        }
    }
}

/// A catalog product of a Stripe app is a price id (wins) or a product id (RevenueCat's rule).
pub fn product_id_of_price(
    price: Option<&StripePrice>,
    catalog: &dyn Catalog,
) -> Result<String, MapError> {
    let price = price.ok_or(MapError::NoPrice)?;
    let product = id_of(price.product.as_ref()).map(str::to_owned);
    if catalog.product_type(&price.id).is_some() {
        return Ok(price.id.clone());
    }
    if let Some(product) = &product
        && catalog.product_type(product).is_some()
    {
        return Ok(product.clone());
    }
    Ok(product.unwrap_or_else(|| price.id.clone()))
}

/// The subscription's invoice id under both API shapes (before 2025-03-31 `subscription`, after
/// `parent.subscription_details`).
pub fn invoice_subscription_id(inv: &StripeInvoice) -> Option<&str> {
    id_of(inv.subscription.as_ref()).or_else(|| {
        inv.parent
            .as_ref()
            .and_then(|parent| parent.subscription_details.as_ref())
            .and_then(|details| id_of(details.subscription.as_ref()))
    })
}

/// `invoicePaid`: the invoice is paid (status, or the older `paid` boolean).
pub fn invoice_paid(inv: &StripeInvoice) -> bool {
    inv.status.as_deref() == Some("paid") || inv.paid == Some(true)
}

/// The current period: on the subscription before API 2025-03-31, on its item after.
fn period_of(sub: &StripeSubscription) -> (Option<DateTime<Utc>>, Option<DateTime<Utc>>) {
    let item = sub.items.data.first();
    (
        sec(item
            .and_then(|item| item.current_period_start)
            .or(sub.current_period_start)),
        sec(item
            .and_then(|item| item.current_period_end)
            .or(sub.current_period_end)),
    )
}

/// The list price of a subscription item in the subscription's currency: the price's
/// `currency_options` entry for that currency (multi-currency prices), else the price's own amount
/// labelled with the price's own currency.
fn unit_price_of(price: &StripePrice, quantity: i64, subscription_currency: &str) -> Option<Price> {
    let option = price
        .currency_options
        .as_ref()
        .and_then(|options| options.get(&subscription_currency.to_ascii_lowercase()))
        .and_then(|option| option.unit_amount);
    if let Some(option) = option {
        return Some(Price {
            amount: from_minor(option * quantity, subscription_currency),
            currency: subscription_currency.to_uppercase(),
            tax: None,
        });
    }
    let unit = price.unit_amount?;
    let own = price
        .currency
        .clone()
        .unwrap_or_else(|| subscription_currency.to_owned())
        .to_uppercase();
    Some(Price {
        amount: from_minor(unit * quantity, &own),
        currency: own,
        tax: None,
    })
}

/// The tax on an invoice in the lowest denomination: `total_taxes` (API versions from 2025-03-31),
/// `tax` (earlier ones), else `total` − `total_excluding_tax`. `None` when the invoice says nothing
/// about tax.
pub fn invoice_tax(inv: &StripeInvoice) -> Option<i64> {
    if let Some(taxes) = &inv.total_taxes {
        return Some(taxes.iter().map(|tax| tax.amount.unwrap_or(0)).sum());
    }
    if let Some(tax) = inv.tax {
        return Some(tax);
    }
    match (inv.total, inv.total_excluding_tax) {
        (Some(total), Some(excluding)) => Some((total - excluding).max(0)),
        _ => None,
    }
}

/// The tax inside what was paid: a credit balance or a partial payment pays less than the invoice
/// total, and the tax shrinks in proportion (amount paid ÷ total).
pub fn paid_tax(inv: &StripeInvoice, paid: i64) -> Option<i64> {
    let tax = invoice_tax(inv)?;
    match inv.total {
        Some(total) if total > 0 && paid < total => {
            Some(((tax as f64 * paid as f64) / total as f64).round() as i64)
        }
        _ => Some(tax),
    }
}

/// A price with the tax Stripe reported inside it (lowest denomination), never more than the price.
fn with_tax(price: Price, tax_minor: Option<i64>, currency: &str) -> Price {
    match tax_minor {
        Some(tax) => {
            let tax = from_minor(tax.max(0), currency);
            Price {
                tax: Some(price.amount.abs().min(tax)),
                ..price
            }
        }
        None => price,
    }
}

/// The offer fields a subscription period carries. `Keep` means "not a new period": the stored
/// offer stays (a proration or an unpaid renewal does not change it).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OfferFields {
    Keep,
    Set {
        offer_type: Option<OfferType>,
        offer_id: Option<String>,
    },
}

impl OfferFields {
    pub fn set(offer_type: Option<OfferType>, offer_id: Option<String>) -> Self {
        Self::Set {
            offer_type,
            offer_id,
        }
    }

    pub fn is_keep(&self) -> bool {
        matches!(self, Self::Keep)
    }
}

/// The inputs every subscription mapping needs.
#[derive(Clone, Copy)]
pub struct MapContext<'a> {
    pub catalog: &'a dyn Catalog,
    pub now: DateTime<Utc>,
    pub register_on: RegisterOn,
    pub stored: Option<&'a StoredPeriod>,
}

/// A Stripe subscription as one chain keyed by its id; each paid invoice is a period (transaction id
/// = invoice id).
///
/// - `trialing`: trial until `trial_end`, price 0.
/// - `active`: the current period, paid by the latest invoice.
/// - `past_due`: the renewal invoice is open — a billing issue, access to the end of the paid period,
///   grace until the invoice's next payment attempt.
/// - `unpaid`: a billing issue, access ended at the end of the paid period.
/// - `canceled`: access ended at `ended_at`; a payment-failed cancellation is a billing error.
/// - `paused`: (trial ended without a payment method) access ended.
/// - `cancel_at_period_end` / `cancel_at`: auto-renew off (`UNSUBSCRIBE`), access to the period end
///   or `cancel_at`.
/// - `pause_collection` with `resumes_at`: paused until then (`SUBSCRIPTION_PAUSED`).
///
/// A proration invoice in the middle of a period is not a new period.
pub fn map_subscription(
    sub: &StripeSubscription,
    ctx: MapContext<'_>,
) -> Result<VerifiedSubscription, MapError> {
    let item = sub.items.data.first().ok_or(MapError::NoItems)?;
    if sub.status == "incomplete_expired" {
        return Err(MapError::IncompleteExpired);
    }
    let product_id = product_id_of_price(Some(&item.price), ctx.catalog)?;
    let (p_start, p_end) = period_of(sub);
    let origin = sec(sub.start_date)
        .or_else(|| sec(sub.created))
        .or(p_start)
        .unwrap_or(ctx.now);
    let start = p_start.unwrap_or(origin);
    let end = p_end.unwrap_or(start);
    let inv = sub.latest_invoice.as_ref().and_then(Expandable::object);
    let currency = inv
        .and_then(|inv| inv.currency.clone())
        .or_else(|| sub.currency.clone())
        .or_else(|| item.price.currency.clone())
        .unwrap_or_else(|| "usd".to_owned())
        .to_uppercase();
    let country = inv
        .and_then(|inv| inv.customer_address.as_ref())
        .and_then(|address| address.country.clone());
    let unit_price = unit_price_of(&item.price, item.quantity.unwrap_or(1), &currency);

    let open_counts = ctx.register_on == RegisterOn::InvoiceCreated;
    if sub.status == "incomplete" && !open_counts {
        return Err(MapError::FirstInvoiceUnpaid);
    }
    let proration =
        inv.and_then(|inv| inv.billing_reason.as_deref()) == Some("subscription_update");
    let paid = inv.is_none()
        || inv.is_some_and(invoice_paid)
        || (open_counts
            && inv.and_then(|inv| inv.status.as_deref()) == Some("open")
            && sub.status != "past_due"
            && sub.status != "unpaid");
    let trial_end = sec(sub.trial_end);
    let trial = sub.status == "trialing"
        || trial_end.is_some_and(|trial_end| trial_end >= end && start < trial_end);

    let mut purchase_date = start;
    let mut expires_date = if trial { trial_end.unwrap_or(end) } else { end };
    let mut store_transaction_id = inv
        .map(|inv| inv.id.clone())
        .or_else(|| {
            ctx.stored
                .and_then(|stored| stored.store_transaction_id.clone())
        })
        .unwrap_or_else(|| sub.id.clone());
    // A paid invoice costs what was paid; an open one that counts (register_on invoice_created)
    // what is due.
    let invoice_amount = inv.and_then(|inv| {
        if invoice_paid(inv) {
            inv.amount_paid
        } else {
            inv.amount_due.or(inv.total)
        }
    });
    let invoice_price = match (inv, paid, proration, invoice_amount) {
        (Some(inv), true, false, Some(amount)) => {
            let price = Price {
                amount: from_minor(amount, &currency),
                currency: currency.clone(),
                tax: None,
            };
            Some(with_tax(price, paid_tax(inv, amount), &currency))
        }
        _ => None,
    };
    let mut price = if trial {
        Some(Price {
            amount: 0.0,
            currency: currency.clone(),
            tax: None,
        })
    } else {
        invoice_price.or_else(|| unit_price.clone())
    };
    let mut billing_issues_detected_at = None;
    let mut grace_period_expires_date = None;
    let mut unsubscribe_detected_at = None;
    let mut cancel_reason: Option<SubscriptionCancelReason> = None;
    let mut auto_resume_date = None;

    if proration && let Some(stored) = ctx.stored {
        // A mid-period proration invoice: same period, same transaction, the period's own price.
        store_transaction_id = stored
            .store_transaction_id
            .clone()
            .unwrap_or(store_transaction_id);
        price = stored.price.clone().or(price);
    }
    let renewal_unpaid = !paid
        && !trial
        && inv.and_then(|inv| inv.billing_reason.as_deref()) != Some("subscription_create");
    if renewal_unpaid {
        // Stripe moved to the new period, but nobody has paid for it: the paid period is the one
        // before.
        purchase_date = ctx.stored.map_or(origin, |stored| stored.purchase_date);
        store_transaction_id = ctx
            .stored
            .and_then(|stored| stored.store_transaction_id.clone())
            .unwrap_or_else(|| sub.id.clone());
        price = ctx
            .stored
            .and_then(|stored| stored.price.clone())
            .or_else(|| unit_price.clone());
        expires_date = start;
    }

    match sub.status.as_str() {
        "past_due" | "unpaid" => {
            billing_issues_detected_at = Some(ctx.now);
            unsubscribe_detected_at = Some(ctx.now);
            cancel_reason = Some(SubscriptionCancelReason::BillingError);
            expires_date = min_date(expires_date, start);
            let retry = sec(inv.and_then(|inv| inv.next_payment_attempt));
            if sub.status == "past_due"
                && let Some(retry) = retry
                && retry > ctx.now
            {
                grace_period_expires_date = Some(retry);
            }
        }
        "canceled" => {
            let ended = sec(sub.ended_at)
                .or_else(|| sec(sub.canceled_at))
                .unwrap_or(ctx.now);
            expires_date = min_date(expires_date, ended);
            unsubscribe_detected_at = sec(sub.canceled_at).or(Some(ended));
            if sub
                .cancellation_details
                .as_ref()
                .and_then(|details| details.reason.as_deref())
                == Some("payment_failed")
            {
                cancel_reason = Some(SubscriptionCancelReason::BillingError);
                billing_issues_detected_at = unsubscribe_detected_at;
            }
        }
        "paused" => {
            expires_date = min_date(expires_date, ctx.now);
        }
        _ => {}
    }
    if sub.status != "canceled" && (sub.cancel_at_period_end || sub.cancel_at.is_some()) {
        unsubscribe_detected_at = unsubscribe_detected_at
            .or_else(|| sec(sub.canceled_at))
            .or(Some(ctx.now));
        if sub
            .cancellation_details
            .as_ref()
            .and_then(|details| details.reason.as_deref())
            == Some("payment_failed")
        {
            cancel_reason = Some(SubscriptionCancelReason::BillingError);
        }
        if let Some(at) = sec(sub.cancel_at) {
            expires_date = min_date(expires_date, at);
        }
    }
    let resumes = sec(sub
        .pause_collection
        .as_ref()
        .and_then(|pause| pause.resumes_at));
    if sub.pause_collection.is_some()
        && let Some(resumes) = resumes
        && resumes > ctx.now
    {
        auto_resume_date = Some(resumes);
    }

    let period_type = if trial {
        PeriodType::Trial
    } else {
        PeriodType::Normal
    };
    let offer = offer_of_invoice(
        trial,
        if renewal_unpaid || proration {
            None
        } else {
            inv
        },
        ctx.stored.is_some(),
    );
    let (offer_type, offer_id) = match offer {
        OfferFields::Keep => (None, None),
        OfferFields::Set {
            offer_type,
            offer_id,
        } => (offer_type, offer_id),
    };
    Ok(VerifiedSubscription {
        store: Store::Stripe,
        store_key: sub.id.clone(),
        product_identifier: product_id.clone(),
        product_plan_identifier: None,
        is_sandbox: !sub.livemode,
        purchase_date,
        original_purchase_date: origin,
        expires_date: Some(expires_date),
        period_type,
        unsubscribe_detected_at,
        billing_issues_detected_at,
        grace_period_expires_date,
        refunded_at: None,
        auto_resume_date,
        store_transaction_id,
        original_transaction_id: Some(sub.id.clone()),
        price,
        country_code: country,
        auto_renew_product_id: Some(product_id),
        cancel_reason,
        offer_type,
        offer_id,
    })
}

/// The offer a Stripe period was bought with: a trial is a free trial; an invoice a coupon discounted
/// is an offer code when the customer redeemed a promotion code, else a promotional offer. `Keep`
/// keeps the stored offer (a proration or an unpaid renewal is not a new period).
pub fn offer_of_invoice(trial: bool, inv: Option<&StripeInvoice>, has_stored: bool) -> OfferFields {
    if trial {
        return OfferFields::set(Some(OfferType::FreeTrial), None);
    }
    let Some(inv) = inv else {
        return if has_stored {
            OfferFields::Keep
        } else {
            OfferFields::set(None, None)
        };
    };
    let discounted = inv
        .total_discount_amounts
        .as_ref()
        .is_some_and(|amounts| amounts.iter().any(|amount| amount.amount > 0))
        || inv
            .discounts
            .as_ref()
            .is_some_and(|discounts| !discounts.is_empty());
    if !discounted {
        return OfferFields::set(None, None);
    }
    let objects = inv
        .discounts
        .as_ref()
        .map(|discounts| {
            discounts
                .iter()
                .filter_map(Expandable::object)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let code = objects
        .iter()
        .filter_map(|discount| discount.promotion_code.as_ref())
        .map(Expandable::id)
        .find(|id| !id.is_empty())
        .map(str::to_owned);
    let coupon = objects
        .iter()
        .filter_map(|discount| {
            discount
                .coupon
                .as_ref()
                .map(|coupon| coupon.id.as_str())
                .or_else(|| {
                    discount
                        .source
                        .as_ref()
                        .and_then(|source| source.coupon.as_ref())
                        .map(Expandable::id)
                })
        })
        .find(|id| !id.is_empty())
        .map(str::to_owned);
    match code {
        Some(code) => OfferFields::set(Some(OfferType::OfferCode), Some(code)),
        None => OfferFields::set(Some(OfferType::Promotional), coupon),
    }
}

/// A paid Checkout Session in payment mode: one one-time purchase per line item, keyed by the
/// PaymentIntent.
pub fn map_checkout_one_time(
    session: &StripeCheckoutSession,
    catalog: &dyn Catalog,
    now: DateTime<Utc>,
) -> Result<Vec<VerifiedOneTime>, MapError> {
    let items = session
        .line_items
        .as_ref()
        .map(|items| items.data.as_slice())
        .unwrap_or_default();
    if items.is_empty() {
        return Err(MapError::NoLineItems);
    }
    let key = id_of(session.payment_intent.as_ref())
        .map(str::to_owned)
        .unwrap_or_else(|| session.id.clone());
    let mut purchases = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let product_identifier = product_id_of_price(item.price.as_ref(), catalog)?;
        let currency = item
            .currency
            .clone()
            .or_else(|| session.currency.clone())
            .or_else(|| item.price.as_ref().and_then(|price| price.currency.clone()))
            .unwrap_or_else(|| "usd".to_owned())
            .to_uppercase();
        let price = item.amount_total.map(|amount| {
            with_tax(
                Price {
                    amount: from_minor(amount, &currency),
                    currency: currency.clone(),
                    tax: None,
                },
                item.amount_tax,
                &currency,
            )
        });
        purchases.push(VerifiedOneTime {
            store: Store::Stripe,
            product_identifier: product_identifier.clone(),
            store_transaction_id: if index == 0 {
                key.clone()
            } else {
                format!("{key}:{index}")
            },
            is_sandbox: !session.livemode,
            is_consumable: catalog.product_type(&product_identifier) == Some("consumable"),
            purchase_date: sec(session.created).unwrap_or(now),
            refunded_at: None,
            price,
            country_code: session
                .customer_details
                .as_ref()
                .and_then(|details| details.address.as_ref())
                .and_then(|address| address.country.clone()),
        });
    }
    Ok(purchases)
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

/// `VerifiedSubscription` (`stores/types.ts`), the fields Stripe sets.
#[derive(Debug, Clone, PartialEq)]
pub struct VerifiedSubscription {
    pub store: Store,
    /// The chain: Stripe's subscription id.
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
    /// The offer this period was bought with, and the store's offer id.
    pub offer_type: Option<OfferType>,
    pub offer_id: Option<String>,
}

impl VerifiedSubscription {
    pub fn kind(&self) -> PurchaseKind {
        PurchaseKind::Subscription
    }
}

/// `VerifiedOneTime`: a one-time Checkout purchase proven by Stripe.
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
