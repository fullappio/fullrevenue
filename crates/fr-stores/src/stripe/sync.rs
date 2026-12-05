//! The decisions a verified Stripe event or token leads to, with the database removed.
//!
//! Ported from `apps/server/src/stores/stripe/sync.ts` (and the token routing of `index.ts`, which
//! the same adapter calls). The adapter reads the subscription or one-time row it stores and passes
//! it in; these functions decide whether to ignore the message, which reads to do, what purchase to
//! apply and under which app user id. Event types (`INITIAL_PURCHASE`, `RENEWAL`, `CANCELLATION`,
//! `BILLING_ISSUE`, `PRODUCT_CHANGE`, `EXPIRATION`, …) are derived from the old and new state by
//! `fr-core`'s `apply`: the sync only decides that state.
//!
//! Three adapter duties are named in the plans and stay impure: reading Stripe (behind
//! [`crate::stripe::api::StripeTransport`]), looking up the customer the purchase belongs to, and
//! calling `applyFromStore`.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use fr_core::{PeriodType, Price};
use serde::Serialize;
use serde_json::Value;

use crate::stripe::api::{
    StripeCharge, StripeCheckoutSession, StripeEvent, StripeInvoice, StripeSubscription, id_of,
};
use crate::stripe::map::{
    Catalog, MapContext, MapError, RegisterOn, StoredPeriod, VerifiedOneTime, VerifiedPurchase,
    VerifiedSubscription, invoice_subscription_id, map_checkout_one_time, map_subscription,
};

/// `SUBSCRIPTION_EVENTS`: every event about a subscription re-reads it from Stripe.
pub const SUBSCRIPTION_EVENTS: &[&str] = &[
    "customer.subscription.created",
    "customer.subscription.updated",
    "customer.subscription.deleted",
    "customer.subscription.paused",
    "customer.subscription.resumed",
    "customer.subscription.trial_will_end",
    "customer.subscription.pending_update_applied",
    "customer.subscription.pending_update_expired",
];

/// `INVOICE_EVENTS`: every invoice event re-reads the invoice's subscription.
pub const INVOICE_EVENTS: &[&str] = &[
    "invoice.updated",
    "invoice.paid",
    "invoice.payment_succeeded",
    "invoice.payment_failed",
    "invoice.marked_uncollectible",
    "invoice.voided",
];

pub fn is_subscription_event(event_type: &str) -> bool {
    SUBSCRIPTION_EVENTS.contains(&event_type)
}

pub fn is_invoice_event(event_type: &str) -> bool {
    INVOICE_EVENTS.contains(&event_type)
}

/// What one verified event must re-read and apply. Everything about a subscription is re-read from
/// Stripe, so event order does not matter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EventRoute {
    /// Re-read and apply this subscription (`customer.subscription.*`).
    SyncSubscription(String),
    /// Re-read and apply this Checkout Session (`checkout.session.completed`,
    /// `checkout.session.async_payment_succeeded`).
    SyncCheckoutSession(String),
    /// A full refund to apply (`charge.refunded`); the object is a charge.
    Refund,
    /// Nothing to apply; the optional sandbox flag is what Stripe's `livemode` said.
    Ignored { sandbox: bool },
}

/// `handleStripeEvent`'s routing, without the reads.
pub fn route_event(event: &StripeEvent) -> EventRoute {
    let sandbox = event.livemode == Some(false);
    let object = &event.data.object;
    if is_subscription_event(&event.event_type) {
        return match object.get("id").and_then(Value::as_str) {
            Some(id) => EventRoute::SyncSubscription(id.to_owned()),
            None => EventRoute::Ignored { sandbox },
        };
    }
    if is_invoice_event(&event.event_type) {
        return match invoice_subscription_id_of(object) {
            Some(id) => EventRoute::SyncSubscription(id),
            None => EventRoute::Ignored { sandbox },
        };
    }
    if event.event_type == "checkout.session.completed"
        || event.event_type == "checkout.session.async_payment_succeeded"
    {
        return match object.get("id").and_then(Value::as_str) {
            Some(id) => EventRoute::SyncCheckoutSession(id.to_owned()),
            None => EventRoute::Ignored { sandbox },
        };
    }
    if event.event_type == "charge.refunded" {
        return EventRoute::Refund;
    }
    EventRoute::Ignored { sandbox }
}

/// [`invoice_subscription_id`] from the event's JSON object (both API shapes).
fn invoice_subscription_id_of(object: &Value) -> Option<String> {
    if let Some(subscription) = object.get("subscription").and_then(|value| match value {
        Value::String(id) => Some(id.clone()),
        Value::Object(map) => map.get("id").and_then(Value::as_str).map(str::to_owned),
        _ => None,
    }) {
        return Some(subscription);
    }
    object
        .get("parent")
        .and_then(|parent| parent.get("subscription_details"))
        .and_then(|details| details.get("subscription"))
        .and_then(|value| match value {
            Value::String(id) => Some(id.clone()),
            Value::Object(map) => map.get("id").and_then(Value::as_str).map(str::to_owned),
            _ => None,
        })
}

/// The status a notification handler reports (`SyncResult.status`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SyncStatus {
    /// The purchase was applied.
    Processed,
    /// Stripe proved a purchase no customer owns, and tracking new purchases is off.
    UnknownPurchase,
    /// The message needs no change.
    Ignored,
}

impl SyncStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Processed => "processed",
            Self::UnknownPurchase => "unknown_purchase",
            Self::Ignored => "ignored",
        }
    }
}

/// `SyncResult`: the status and, when the payload said, whether the purchase is a sandbox one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct SyncResult {
    pub status: SyncStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sandbox: Option<bool>,
}

impl SyncResult {
    pub fn new(status: SyncStatus, sandbox: Option<bool>) -> Self {
        Self { status, sandbox }
    }

    pub fn processed(sandbox: bool) -> Self {
        Self::new(SyncStatus::Processed, Some(sandbox))
    }

    pub fn unknown_purchase(sandbox: bool) -> Self {
        Self::new(SyncStatus::UnknownPurchase, Some(sandbox))
    }

    pub fn ignored(sandbox: Option<bool>) -> Self {
        Self::new(SyncStatus::Ignored, sandbox)
    }
}

// ---- App user ids and offers -------------------------------------------------------------------

/// `appUserIdFor`: which app user id a purchase first seen in a webhook belongs to (only with "track
/// new purchases"): a metadata key (default `app_user_id`), the Stripe customer id, or an anonymous
/// id (`None` here).
pub fn app_user_id_for(
    credentials: &Value,
    metadata: Option<&BTreeMap<String, String>>,
    customer: Option<&str>,
) -> Option<String> {
    let source = credentials
        .get("app_user_id_source")
        .and_then(Value::as_str);
    match source {
        Some("anonymous") => return None,
        Some("customer_id") => return customer.map(str::to_owned),
        _ => {}
    }
    let key = credentials
        .get("app_user_id_metadata_key")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|key| !key.is_empty())
        .unwrap_or("app_user_id");
    metadata?
        .get(key)
        .map(|value| value.trim())
        .filter(|value| !value.is_empty())
        .map(|value| value.chars().take(100).collect())
}

/// The offering a FullRevenue hosted checkout presented (metadata `fr_offering`, only on sessions
/// that carry `fr_checkout`).
pub fn offering_of(metadata: Option<&BTreeMap<String, String>>) -> Option<String> {
    let metadata = metadata?;
    let checkout = metadata.get("fr_checkout")?;
    if checkout.is_empty() {
        return None;
    }
    metadata
        .get("fr_offering")
        .filter(|offering| !offering.is_empty())
        .map(|offering| offering.chars().take(100).collect())
}

/// `track_new_purchases`: give an unknown purchase a new anonymous customer.
pub fn tracks_new_purchases(credentials: &Value) -> bool {
    credentials.get("track_new_purchases") == Some(&Value::Bool(true))
}

// ---- Stored rows -------------------------------------------------------------------------------

/// The stored subscription columns `mergeSnapshot` reads (`subRowToVerified`'s inputs).
#[derive(Debug, Clone, PartialEq)]
pub struct StoredSubscription {
    pub store_transaction_id: Option<String>,
    pub purchase_date: DateTime<Utc>,
    pub period_type: PeriodType,
    pub price: Option<Price>,
    pub expires_date: Option<DateTime<Utc>>,
    pub refunded_at: Option<DateTime<Utc>>,
    pub billing_issues_detected_at: Option<DateTime<Utc>>,
    pub unsubscribe_detected_at: Option<DateTime<Utc>>,
}

/// The stored one-time purchase, as `nonSubRowToVerified` builds it.
#[derive(Debug, Clone, PartialEq)]
pub struct StoredOneTime {
    pub product_identifier: String,
    pub store_transaction_id: String,
    pub is_sandbox: bool,
    pub is_consumable: bool,
    pub purchase_date: DateTime<Utc>,
    pub refunded_at: Option<DateTime<Utc>>,
    pub price: Option<Price>,
    pub country_code: Option<String>,
}

impl StoredOneTime {
    pub fn to_verified(&self) -> VerifiedOneTime {
        VerifiedOneTime {
            store: fr_core::Store::Stripe,
            product_identifier: self.product_identifier.clone(),
            store_transaction_id: self.store_transaction_id.clone(),
            is_sandbox: self.is_sandbox,
            is_consumable: self.is_consumable,
            purchase_date: self.purchase_date,
            refunded_at: self.refunded_at,
            price: self.price.clone(),
            country_code: self.country_code.clone(),
        }
    }
}

/// `mergeSnapshot`: a store snapshot re-read for a notification, merged with the stored chain so
/// re-reading the same state records no new events — the same period keeps its start, type and
/// price (a stored zero for a paid period is a placeholder the paid amount replaces); an access end
/// already in the past stays where it was (a paused or cancelled chain whose end is derived from
/// "now" would otherwise move forward on every read, a false `SUBSCRIPTION_EXTENDED`); a renewal
/// without a price costs what the last period cost; the first time a billing issue or cancellation
/// was seen wins.
pub fn merge_snapshot(
    next: &VerifiedSubscription,
    stored: &StoredSubscription,
    now: DateTime<Utc>,
) -> VerifiedSubscription {
    let mut out = next.clone();
    let stored_price = stored.price.clone();
    if stored.store_transaction_id.as_deref() == Some(out.store_transaction_id.as_str()) {
        out.purchase_date = stored.purchase_date;
        out.period_type = stored.period_type;
        let placeholder = stored_price
            .as_ref()
            .is_some_and(|price| price.amount == 0.0)
            && next.price.as_ref().is_some_and(|price| price.amount > 0.0)
            && stored.period_type != PeriodType::Trial
            && next.period_type != PeriodType::Trial;
        out.price = if placeholder {
            next.price.clone()
        } else {
            stored_price.clone().or_else(|| next.price.clone())
        };
        if let (Some(row_expires), Some(next_expires)) = (stored.expires_date, next.expires_date)
            && row_expires <= now
            && next_expires > row_expires
            && next_expires <= now
        {
            out.expires_date = Some(row_expires);
        }
        if let Some(refunded_at) = stored.refunded_at
            && next.refunded_at.is_none()
        {
            // A refunded period stays refunded, and its access stays ended, however often the
            // store state is re-read.
            out.refunded_at = Some(refunded_at);
            if out
                .expires_date
                .is_some_and(|expires| expires > refunded_at)
            {
                out.expires_date = Some(refunded_at);
            }
        }
    } else if next.price.is_none()
        && let Some(price) = &stored_price
        && price.amount > 0.0
        && next.period_type != PeriodType::Trial
    {
        out.price = Some(price.clone());
    }
    if stored.billing_issues_detected_at.is_some() && next.billing_issues_detected_at.is_some() {
        out.billing_issues_detected_at = stored.billing_issues_detected_at;
    }
    if stored.unsubscribe_detected_at.is_some() && next.unsubscribe_detected_at.is_some() {
        out.unsubscribe_detected_at = stored.unsubscribe_detected_at;
    }
    out
}

/// The stored one-time row, merged into a re-read Checkout purchase: it keeps the first purchase
/// date, the price and a refund.
pub fn merge_one_time(purchase: &mut VerifiedOneTime, stored: &StoredOneTime) {
    purchase.purchase_date = stored.purchase_date;
    purchase.price = stored.price.clone().or_else(|| purchase.price.clone());
    purchase.refunded_at = stored.refunded_at;
}

// ---- Subscription sync -------------------------------------------------------------------------

/// A refund to mark on the period an invoice paid.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefundMark {
    pub invoice_id: String,
    pub at: DateTime<Utc>,
}

/// What the subscription sync needs from outside the payload.
#[derive(Debug, Clone, Copy)]
pub struct SubscriptionSyncOptions<'a> {
    pub register_on: RegisterOn,
    /// The Checkout Session's metadata, when the subscription came from one. The subscription's own
    /// metadata wins when both have a key.
    pub metadata: Option<&'a BTreeMap<String, String>>,
    pub refund: Option<&'a RefundMark>,
    /// The app's credentials: `track_new_purchases`, `app_user_id_source`, `app_user_id_metadata_key`.
    pub credentials: &'a Value,
    pub now: DateTime<Utc>,
}

/// What to apply for a subscription.
#[derive(Debug, Clone, PartialEq)]
pub struct SubscriptionPlan {
    pub purchase: VerifiedSubscription,
    /// An unknown purchase becomes a new anonymous customer (tracking, or a hosted checkout).
    pub create_if_unknown: bool,
    /// The app user id the purchase is attributed to, when the app can name one.
    pub app_user_hint: Option<String>,
    /// The offering a FullRevenue hosted checkout presented.
    pub presented_offering_id: Option<String>,
}

impl SubscriptionPlan {
    /// `syncSubscription`'s status once the adapter tried to apply the purchase.
    pub fn result(&self, applied: bool) -> SyncResult {
        let status = if applied {
            SyncStatus::Processed
        } else {
            SyncStatus::UnknownPurchase
        };
        SyncResult::new(status, Some(self.purchase.is_sandbox))
    }
}

/// `syncSubscription`: the subscription as Stripe reports it now, merged with the stored chain and
/// marked refunded when the event is a refund of the invoice that paid this period.
pub fn sync_subscription(
    sub: &StripeSubscription,
    stored: Option<&StoredSubscription>,
    options: &SubscriptionSyncOptions<'_>,
    catalog: &dyn Catalog,
) -> Result<SubscriptionPlan, MapError> {
    let stored_period = stored.map(|stored| StoredPeriod {
        store_transaction_id: stored.store_transaction_id.clone(),
        purchase_date: stored.purchase_date,
        price: stored.price.clone(),
    });
    let mut purchase = map_subscription(
        sub,
        MapContext {
            catalog,
            now: options.now,
            register_on: options.register_on,
            stored: stored_period.as_ref(),
        },
    )?;
    if let Some(stored) = stored {
        purchase = merge_snapshot(&purchase, stored, options.now);
    }
    if let Some(refund) = options.refund
        && refund.invoice_id == purchase.store_transaction_id
    {
        purchase.refunded_at = stored
            .and_then(|stored| stored.refunded_at)
            .or(Some(refund.at));
        if let Some(expires) = purchase.expires_date {
            purchase.expires_date = Some(expires.min(refund.at));
        }
        purchase.grace_period_expires_date = None;
    }
    let mut meta = options.metadata.cloned().unwrap_or_default();
    if let Some(subscription) = &sub.metadata {
        meta.extend(
            subscription
                .iter()
                .map(|(key, value)| (key.clone(), value.clone())),
        );
    }
    // A subscription from FullRevenue's hosted checkout names its app user id itself and is always
    // tracked.
    let web = meta
        .get("fr_app_user_id")
        .filter(|id| !id.is_empty())
        .map(|id| id.chars().take(100).collect::<String>());
    let has_web = web.is_some();
    // Also for a known row: an anonymous owner (the first webhook came before the session's
    // metadata) is merged into the named user.
    let track = tracks_new_purchases(options.credentials);
    let hint = if has_web || track {
        web.or_else(|| {
            app_user_id_for(
                options.credentials,
                Some(&meta),
                id_of(sub.customer.as_ref()),
            )
        })
    } else {
        None
    };
    Ok(SubscriptionPlan {
        create_if_unknown: track || has_web,
        app_user_hint: hint,
        presented_offering_id: offering_of(Some(&meta)),
        purchase,
    })
}

// ---- Checkout Session sync ---------------------------------------------------------------------

/// What to apply for a completed Checkout Session.
#[derive(Debug, Clone, PartialEq)]
pub enum CheckoutPlan {
    /// Nothing to apply (not complete, unpaid, or a setup session).
    Ignored { sandbox: Option<bool> },
    /// The session's subscription: re-read and apply it (with the session's metadata).
    Subscription {
        subscription_id: String,
        metadata: Option<BTreeMap<String, String>>,
    },
    /// The session's one-time purchases, keyed by the PaymentIntent.
    Purchases {
        purchases: Vec<VerifiedOneTime>,
        create_if_unknown: bool,
        app_user_hint: Option<String>,
        presented_offering_id: Option<String>,
    },
}

/// What the Checkout sync needs from outside the payload.
#[derive(Debug, Clone, Copy)]
pub struct CheckoutSyncOptions<'a> {
    /// The app's credentials: `track_new_purchases`, `app_user_id_source`, `app_user_id_metadata_key`.
    pub credentials: &'a Value,
    /// The stored one-time rows, by store transaction id.
    pub stored: &'a [StoredOneTime],
    pub now: DateTime<Utc>,
}

/// `syncCheckoutSession`: the session's subscription, or its one-time purchases.
pub fn sync_checkout_session(
    session: &StripeCheckoutSession,
    options: &CheckoutSyncOptions<'_>,
    catalog: &dyn Catalog,
) -> Result<CheckoutPlan, MapError> {
    if session.status.as_deref() != Some("complete") {
        return Ok(CheckoutPlan::Ignored {
            sandbox: Some(!session.livemode),
        });
    }
    if session.mode == "subscription" {
        return match id_of(session.subscription.as_ref()) {
            Some(subscription_id) => Ok(CheckoutPlan::Subscription {
                subscription_id: subscription_id.to_owned(),
                metadata: session.metadata.clone(),
            }),
            None => Ok(CheckoutPlan::Ignored { sandbox: None }),
        };
    }
    if session.mode != "payment"
        || !matches!(
            session.payment_status.as_deref(),
            Some("paid" | "no_payment_required")
        )
    {
        return Ok(CheckoutPlan::Ignored {
            sandbox: Some(!session.livemode),
        });
    }
    let track = tracks_new_purchases(options.credentials);
    let hint = if track {
        app_user_id_for(
            options.credentials,
            session.metadata.as_ref(),
            id_of(session.customer.as_ref()),
        )
    } else {
        None
    };
    let mut purchases = map_checkout_one_time(session, catalog, options.now)?;
    for purchase in &mut purchases {
        if let Some(stored) = options
            .stored
            .iter()
            .find(|stored| stored.store_transaction_id == purchase.store_transaction_id)
        {
            merge_one_time(purchase, stored);
        }
    }
    Ok(CheckoutPlan::Purchases {
        purchases,
        create_if_unknown: track,
        app_user_hint: hint,
        presented_offering_id: offering_of(session.metadata.as_ref()),
    })
}

// ---- Receipt tokens ----------------------------------------------------------------------------

/// What a `fetch_token` names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenKind {
    Subscription,
    CheckoutSession,
}

/// `purchasesForToken`'s first step: `sub_…` or `cs_…`.
pub fn token_kind(token: &str) -> Result<TokenKind, MapError> {
    let token = token.trim();
    if token.starts_with("sub_") {
        Ok(TokenKind::Subscription)
    } else if token.starts_with("cs_") {
        Ok(TokenKind::CheckoutSession)
    } else {
        Err(MapError::BadToken)
    }
}

/// What a token verified: a subscription, or a Checkout Session's subscription or one-time items.
#[derive(Debug, Clone, PartialEq)]
pub struct TokenPurchases {
    pub purchases: Vec<VerifiedPurchase>,
    pub metadata: BTreeMap<String, String>,
    pub customer: Option<String>,
}

#[derive(Clone, Copy)]
pub struct TokenContext<'a> {
    pub catalog: &'a dyn Catalog,
    pub register_on: RegisterOn,
    pub now: DateTime<Utc>,
    /// The stored period of the subscription, when the adapter found one (a receipt re-post).
    pub stored: Option<&'a StoredPeriod>,
}

/// `purchasesForToken` with the reads passed in: the subscription for a `sub_` token (or the
/// session's subscription for a `cs_` token), the session for a `cs_` token.
pub fn purchases_for_token(
    kind: TokenKind,
    subscription: Option<&StripeSubscription>,
    session: Option<&StripeCheckoutSession>,
    context: TokenContext<'_>,
) -> Result<TokenPurchases, MapError> {
    match kind {
        TokenKind::Subscription => {
            let subscription = subscription.ok_or(MapError::BadToken)?;
            let purchase = map_subscription(
                subscription,
                MapContext {
                    catalog: context.catalog,
                    now: context.now,
                    register_on: context.register_on,
                    stored: context.stored,
                },
            )?;
            Ok(TokenPurchases {
                purchases: vec![VerifiedPurchase::Subscription(purchase)],
                metadata: subscription.metadata.clone().unwrap_or_default(),
                customer: id_of(subscription.customer.as_ref()).map(str::to_owned),
            })
        }
        TokenKind::CheckoutSession => {
            let session = session.ok_or(MapError::BadToken)?;
            match session.status.as_deref() {
                Some("expired") => return Err(MapError::CheckoutExpired),
                Some("open") => return Err(MapError::CheckoutNotCompleted),
                _ => {}
            }
            if session.mode == "subscription" {
                if id_of(session.subscription.as_ref())
                    .filter(|id| !id.is_empty())
                    .is_none()
                {
                    return Err(MapError::CheckoutWithoutSubscription);
                }
                let subscription = subscription.ok_or(MapError::BadToken)?;
                let purchase = map_subscription(
                    subscription,
                    MapContext {
                        catalog: context.catalog,
                        now: context.now,
                        register_on: context.register_on,
                        stored: context.stored,
                    },
                )?;
                let mut metadata = session.metadata.clone().unwrap_or_default();
                if let Some(own) = &subscription.metadata {
                    metadata.extend(own.iter().map(|(key, value)| (key.clone(), value.clone())));
                }
                return Ok(TokenPurchases {
                    purchases: vec![VerifiedPurchase::Subscription(purchase)],
                    metadata,
                    customer: id_of(session.customer.as_ref()).map(str::to_owned),
                });
            }
            if session.mode == "payment" {
                if !matches!(
                    session.payment_status.as_deref(),
                    Some("paid" | "no_payment_required")
                ) {
                    return Err(MapError::CheckoutPaymentIncomplete);
                }
                let purchases = map_checkout_one_time(session, context.catalog, context.now)?
                    .into_iter()
                    .map(VerifiedPurchase::NonSubscription)
                    .collect();
                return Ok(TokenPurchases {
                    purchases,
                    metadata: session.metadata.clone().unwrap_or_default(),
                    customer: id_of(session.customer.as_ref()).map(str::to_owned),
                });
            }
            Err(MapError::NotAPurchase(session.mode.clone()))
        }
    }
}

// ---- Refunds -----------------------------------------------------------------------------------

/// Whether the adapter has read the invoice a refund names.
#[derive(Debug, Clone, Copy)]
pub enum InvoiceRef<'a> {
    /// Not read yet: the plan asks for it.
    Unfetched,
    /// Read, when it exists.
    Found(&'a StripeInvoice),
    /// Looked up (through `invoice_payments`) and there is none.
    None,
}

/// What a `charge.refunded` event decided.
#[derive(Debug, Clone, PartialEq)]
pub enum RefundPlan {
    /// A partial refund leaves the purchase in place; `sandbox` is set when the charge said.
    Ignored { sandbox: Option<bool> },
    /// Read the invoice the charge names (`GET /v1/invoices/{id}`), then decide again.
    FetchInvoice {
        invoice_id: String,
        refund_at: DateTime<Utc>,
    },
    /// API 2025-03-31: charges no longer name their invoice; read `invoice_payments` for the
    /// PaymentIntent, then decide again.
    LookupInvoice {
        payment_intent: String,
        refund_at: DateTime<Utc>,
    },
    /// The charge names an invoice Stripe no longer knows: the event can never succeed.
    MissingInvoice { invoice_id: String },
    /// The refunded invoice paid a subscription period: re-read and mark it refunded.
    SyncSubscription {
        subscription_id: String,
        invoice_id: String,
        refund_at: DateTime<Utc>,
    },
    /// The PaymentIntent's one-time purchase, marked refunded.
    ApplyOneTime { purchase: VerifiedOneTime },
    /// Nothing stored matches the PaymentIntent.
    UnknownPurchase,
}

/// The moment of the refund: the first refund's creation, else the event's time, capped at `now`.
pub fn refund_at(
    charge: &StripeCharge,
    event_time: DateTime<Utc>,
    now: DateTime<Utc>,
) -> DateTime<Utc> {
    let created = charge
        .refunds
        .as_ref()
        .and_then(|refunds| refunds.data.first())
        .and_then(|refund| refund.created)
        .and_then(|seconds| DateTime::from_timestamp(seconds, 0))
        .unwrap_or(event_time);
    created.min(now)
}

/// A charge is refunded in full (`charge.refunded` or the full amount); partial refunds leave the
/// purchase in place.
pub fn is_full_refund(charge: &StripeCharge) -> bool {
    charge.refunded || charge.amount_refunded >= charge.amount
}

/// `applyRefund`: a full refund of the refunded invoice's subscription period, or a one-time Checkout
/// purchase (keyed by its PaymentIntent).
pub fn apply_refund(
    charge: &StripeCharge,
    invoice: InvoiceRef<'_>,
    stored: Option<&StoredOneTime>,
    event_time: DateTime<Utc>,
    now: DateTime<Utc>,
) -> RefundPlan {
    if !is_full_refund(charge) {
        return RefundPlan::Ignored {
            sandbox: charge.livemode.map(|livemode| !livemode),
        };
    }
    let at = refund_at(charge, event_time, now);
    let payment_intent = id_of(charge.payment_intent.as_ref()).map(str::to_owned);
    let charge_invoice = id_of(charge.invoice.as_ref()).map(str::to_owned);
    let resolved = match (charge_invoice, invoice) {
        (Some(invoice_id), InvoiceRef::Found(inv)) if inv.id == invoice_id => Some(inv),
        (Some(invoice_id), InvoiceRef::Unfetched | InvoiceRef::Found(_)) => {
            return RefundPlan::FetchInvoice {
                invoice_id,
                refund_at: at,
            };
        }
        (Some(invoice_id), InvoiceRef::None) => return RefundPlan::MissingInvoice { invoice_id },
        (None, InvoiceRef::Found(inv)) => Some(inv),
        (None, InvoiceRef::Unfetched) => {
            return match payment_intent {
                Some(payment_intent) => RefundPlan::LookupInvoice {
                    payment_intent,
                    refund_at: at,
                },
                None => RefundPlan::Ignored { sandbox: None },
            };
        }
        (None, InvoiceRef::None) => None,
    };
    if let Some(inv) = resolved
        && let Some(subscription_id) = invoice_subscription_id(inv)
    {
        return RefundPlan::SyncSubscription {
            subscription_id: subscription_id.to_owned(),
            invoice_id: inv.id.clone(),
            refund_at: at,
        };
    }
    if payment_intent.is_none() {
        return RefundPlan::Ignored { sandbox: None };
    }
    match stored {
        Some(stored) => {
            let mut purchase = stored.to_verified();
            purchase.refunded_at = stored.refunded_at.or(Some(at));
            RefundPlan::ApplyOneTime { purchase }
        }
        None => RefundPlan::UnknownPurchase,
    }
}

// ---- Misc --------------------------------------------------------------------------------------

/// `idOf` of a session's subscription in an event payload (the web checkout completion branch).
pub fn event_object_id(event: &StripeEvent) -> Option<&str> {
    event.data.object.get("id").and_then(Value::as_str)
}

/// A subscription's customer id, for attribution.
pub fn subscription_customer(subscription: &StripeSubscription) -> Option<&str> {
    id_of(subscription.customer.as_ref())
}
