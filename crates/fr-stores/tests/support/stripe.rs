//! Fixtures for the Stripe tests: objects in Stripe's documented shapes, like
//! `apps/server/test/stripe-helpers.ts`, and the catalog the mapping reads.

#![allow(dead_code)]

use std::collections::BTreeMap;

use chrono::{DateTime, Duration, Utc};
use fr_stores::stripe::{
    StripeApiError, StripeCharge, StripeCheckoutSession, StripeCurrencyOption, StripeEvent,
    StripeInvoice, StripePauseCollection, StripePrice, StripeRecurring, StripeSubscription,
    StripeSubscriptionItem, StripeSubscriptionItems,
};
use serde_json::{Value, json};

pub const KEY: &str = "rk_test_51TestOnlyFullRevenueFakeKey000000000000000000";
pub const WHSEC: &str = "whsec_testonlyfullrevenuesigningsecret0000";
pub const SUB: &str = "sub_1TestSubscription";
pub const DAY: i64 = 86_400;

pub fn t0() -> DateTime<Utc> {
    DateTime::from_timestamp(1_788_264_000, 0).expect("2026-09-01T12:00:00Z")
}

pub fn at(days: i64) -> DateTime<Utc> {
    t0() + Duration::days(days)
}

pub fn secs(date: DateTime<Utc>) -> i64 {
    date.timestamp()
}

pub fn catalog() -> fr_stores::stripe::CatalogMap {
    fr_stores::stripe::CatalogMap::new()
        .with_product("prod_ProMonthly", "subscription", Some("P1M"))
        .with_product("price_1PyAnnual", "subscription", Some("P1Y"))
        .with_product("prod_Coins", "consumable", None)
        .with_product("prod_Lifetime", "non_consumable", None)
}

fn price(
    id: &str,
    product: &str,
    currency: &str,
    unit_amount: i64,
    recurring: Option<(&str, i64)>,
) -> StripePrice {
    StripePrice {
        id: id.to_owned(),
        product: Some(fr_stores::stripe::Expandable::Id(product.to_owned())),
        unit_amount: Some(unit_amount),
        currency: Some(currency.to_owned()),
        currency_options: None,
        recurring: recurring.map(|(interval, interval_count)| StripeRecurring {
            interval: Some(interval.to_owned()),
            interval_count: Some(interval_count),
            trial_period_days: None,
        }),
        price_type: Some(if recurring.is_some() {
            "recurring".to_owned()
        } else {
            "one_time".to_owned()
        }),
        active: Some(true),
    }
}

pub fn price_monthly() -> StripePrice {
    price(
        "price_1PmMonthly",
        "prod_ProMonthly",
        "usd",
        999,
        Some(("month", 1)),
    )
}

pub fn price_annual() -> StripePrice {
    price(
        "price_1PyAnnual",
        "prod_ProAnnual",
        "usd",
        7999,
        Some(("year", 1)),
    )
}

pub fn price_coins() -> StripePrice {
    price("price_1Coins", "prod_Coins", "jpy", 1200, None)
}

pub fn price_lifetime() -> StripePrice {
    price("price_1Lifetime", "prod_Lifetime", "usd", 4999, None)
}

/// `subscription` in the TypeScript helpers.
#[derive(Clone)]
pub struct SubOptions {
    pub id: String,
    pub price: StripePrice,
    pub start: DateTime<Utc>,
    pub period_start: Option<DateTime<Utc>>,
    pub period_end: Option<DateTime<Utc>>,
    pub status: String,
    pub invoice: Option<String>,
    pub invoice_object: Option<StripeInvoice>,
    pub trial_end: Option<DateTime<Utc>>,
    pub cancel_at_period_end: bool,
    pub cancel_at: Option<DateTime<Utc>>,
    pub canceled_at: Option<DateTime<Utc>>,
    pub ended_at: Option<DateTime<Utc>>,
    pub cancel_reason: Option<String>,
    pub pause: Option<StripePauseCollection>,
    pub metadata: Option<BTreeMap<String, String>>,
    pub basil: bool,
    pub livemode: bool,
    pub currency: Option<String>,
}

impl Default for SubOptions {
    fn default() -> Self {
        Self {
            id: SUB.to_owned(),
            price: price_monthly(),
            start: t0(),
            period_start: None,
            period_end: None,
            status: "active".to_owned(),
            invoice: Some("in_1First".to_owned()),
            invoice_object: None,
            trial_end: None,
            cancel_at_period_end: false,
            cancel_at: None,
            canceled_at: None,
            ended_at: None,
            cancel_reason: None,
            pause: None,
            metadata: Some(BTreeMap::from([(
                "app_user_id".to_owned(),
                "web_user_1".to_owned(),
            )])),
            basil: false,
            livemode: false,
            currency: None,
        }
    }
}

pub fn subscription(options: SubOptions) -> StripeSubscription {
    let start = options.start;
    let period_start = options.period_start.unwrap_or(start);
    let period_end = options.period_end.unwrap_or_else(|| at(30));
    StripeSubscription {
        id: options.id.clone(),
        status: options.status,
        livemode: options.livemode,
        customer: Some(fr_stores::stripe::Expandable::Id(
            "cus_TestCustomer1".to_owned(),
        )),
        created: Some(secs(start)),
        start_date: Some(secs(start)),
        current_period_start: (!options.basil).then_some(secs(period_start)),
        current_period_end: (!options.basil).then_some(secs(period_end)),
        trial_start: options.trial_end.map(|_| secs(start)),
        trial_end: options.trial_end.map(secs),
        cancel_at_period_end: options.cancel_at_period_end,
        cancel_at: options.cancel_at.map(secs),
        canceled_at: options.canceled_at.map(secs),
        ended_at: options.ended_at.map(secs),
        cancellation_details: Some(fr_stores::stripe::StripeCancellationDetails {
            reason: options.cancel_reason,
        }),
        pause_collection: options.pause,
        items: StripeSubscriptionItems {
            data: vec![StripeSubscriptionItem {
                id: Some("si_Test1".to_owned()),
                price: options.price,
                quantity: Some(1),
                current_period_start: options.basil.then_some(secs(period_start)),
                current_period_end: options.basil.then_some(secs(period_end)),
            }],
        },
        latest_invoice: options
            .invoice_object
            .map(fr_stores::stripe::Expandable::Object)
            .or(options.invoice.map(fr_stores::stripe::Expandable::Id)),
        metadata: options.metadata,
        currency: options.currency,
    }
}

/// Sets the expanded `latest_invoice` (the store client always expands it).
pub fn with_invoice(
    mut subscription: StripeSubscription,
    invoice: &StripeInvoice,
) -> StripeSubscription {
    subscription.latest_invoice = Some(fr_stores::stripe::Expandable::Object(invoice.clone()));
    subscription
}

/// `invoice` in the TypeScript helpers.
#[derive(Clone)]
pub struct InvoiceOptions {
    pub id: String,
    pub sub: String,
    pub start: DateTime<Utc>,
    pub end: DateTime<Utc>,
    pub reason: Option<String>,
    pub status: String,
    pub amount: i64,
    pub amount_paid: Option<i64>,
    pub next_attempt: Option<DateTime<Utc>>,
    pub basil: bool,
    pub currency: String,
    pub discounts: Option<Value>,
    pub total_discount_amounts: Option<Vec<i64>>,
    pub total_taxes: Option<Vec<i64>>,
    pub tax: Option<i64>,
    pub total_excluding_tax: Option<i64>,
}

impl Default for InvoiceOptions {
    fn default() -> Self {
        Self {
            id: "in_1First".to_owned(),
            sub: SUB.to_owned(),
            start: t0(),
            end: at(30),
            reason: None,
            status: "paid".to_owned(),
            amount: 999,
            amount_paid: None,
            next_attempt: None,
            basil: false,
            currency: "usd".to_owned(),
            discounts: None,
            total_discount_amounts: None,
            total_taxes: None,
            tax: None,
            total_excluding_tax: None,
        }
    }
}

pub fn invoice(options: InvoiceOptions) -> StripeInvoice {
    let paid = options.status == "paid";
    let amount_paid = options
        .amount_paid
        .unwrap_or(if paid { options.amount } else { 0 });
    let mut object = json!({
        "id": options.id,
        "object": "invoice",
        "account_country": "US",
        "amount_due": options.amount,
        "amount_paid": amount_paid,
        "amount_remaining": options.amount - amount_paid,
        "attempt_count": if paid { 1 } else { 2 },
        "billing_reason": options.reason.unwrap_or_else(|| "subscription_create".to_owned()),
        "collection_method": "charge_automatically",
        "currency": options.currency,
        "customer": "cus_TestCustomer1",
        "customer_address": { "city": null, "country": "US", "line1": null, "line2": null, "postal_code": "94107", "state": null },
        "livemode": false,
        "next_payment_attempt": options.next_attempt.map(secs),
        "period_start": secs(options.start),
        "period_end": secs(options.end),
        "status": options.status,
        "total": options.amount,
        "status_transitions": { "paid_at": paid.then(|| secs(options.start)), "finalized_at": secs(options.start) },
    });
    if options.basil {
        object["parent"] = json!({
            "type": "subscription_details",
            "subscription_details": { "subscription": options.sub, "metadata": {} },
        });
    } else {
        object["subscription"] = json!(options.sub);
        object["paid"] = json!(paid);
    }
    if let Some(discounts) = options.discounts {
        object["discounts"] = discounts;
    }
    if let Some(amounts) = options.total_discount_amounts {
        object["total_discount_amounts"] = json!(
            amounts
                .into_iter()
                .map(|amount| json!({ "amount": amount, "discount": "di_1" }))
                .collect::<Vec<_>>()
        );
    }
    if let Some(taxes) = options.total_taxes {
        object["total_taxes"] = json!(
            taxes
                .into_iter()
                .map(|amount| json!({ "amount": amount }))
                .collect::<Vec<_>>()
        );
    }
    if let Some(tax) = options.tax {
        object["tax"] = json!(tax);
    }
    if let Some(excluding) = options.total_excluding_tax {
        object["total_excluding_tax"] = json!(excluding);
    }
    serde_json::from_value(object).expect("a Stripe invoice")
}

#[derive(Clone)]
pub struct SessionItem {
    pub price: StripePrice,
    pub amount: i64,
    pub currency: Option<String>,
    pub tax: Option<i64>,
}

impl SessionItem {
    pub fn new(price: StripePrice, amount: i64) -> Self {
        Self {
            price,
            amount,
            currency: None,
            tax: None,
        }
    }
}

#[derive(Clone)]
pub struct SessionOptions {
    pub id: String,
    pub mode: String,
    pub sub: Option<String>,
    pub status: String,
    pub payment_status: String,
    pub items: Vec<SessionItem>,
    pub metadata: BTreeMap<String, String>,
    pub customer: Option<String>,
    pub pi: Option<String>,
    pub livemode: bool,
}

impl Default for SessionOptions {
    fn default() -> Self {
        Self {
            id: "cs_test".to_owned(),
            mode: "payment".to_owned(),
            sub: None,
            status: "complete".to_owned(),
            payment_status: "paid".to_owned(),
            items: Vec::new(),
            metadata: BTreeMap::from([("app_user_id".to_owned(), "web_user_1".to_owned())]),
            customer: Some("cus_TestCustomer1".to_owned()),
            pi: Some("pi_1TestPayment".to_owned()),
            livemode: false,
        }
    }
}

pub fn checkout_session(options: SessionOptions) -> StripeCheckoutSession {
    let amount_total: i64 = options.items.iter().map(|item| item.amount).sum();
    let currency = options
        .items
        .first()
        .and_then(|item| item.currency.clone())
        .unwrap_or_else(|| "usd".to_owned());
    let line_items = options
        .items
        .iter()
        .enumerate()
        .map(|(index, item)| {
            json!({
                "id": format!("li_{index}"),
                "object": "item",
                "amount_subtotal": item.amount,
                "amount_total": item.amount,
                "amount_tax": item.tax,
                "currency": item.currency.clone().unwrap_or_else(|| currency.clone()),
                "description": "item",
                "price": item.price,
                "quantity": 1,
            })
        })
        .collect::<Vec<_>>();
    let object = json!({
        "id": options.id,
        "object": "checkout.session",
        "amount_total": amount_total,
        "client_reference_id": null,
        "created": secs(t0()),
        "currency": currency,
        "customer": options.customer,
        "customer_details": { "address": { "country": "JP" }, "email": "buyer@example.com", "name": null },
        "livemode": options.livemode,
        "metadata": options.metadata,
        "mode": options.mode,
        "payment_intent": if options.mode == "payment" { options.pi } else { None },
        "payment_status": options.payment_status,
        "status": options.status,
        "subscription": options.sub,
        "url": null,
        "line_items": { "object": "list", "has_more": false, "data": line_items },
    });
    serde_json::from_value(object).expect("a Stripe Checkout Session")
}

#[derive(Clone)]
pub struct ChargeOptions {
    pub id: String,
    pub amount: i64,
    pub refunded: Option<i64>,
    pub invoice: Option<String>,
    pub pi: Option<String>,
    pub refund_at: Option<DateTime<Utc>>,
    pub currency: String,
    pub livemode: bool,
}

impl Default for ChargeOptions {
    fn default() -> Self {
        Self {
            id: "ch_1TestCharge".to_owned(),
            amount: 999,
            refunded: None,
            invoice: None,
            pi: Some("pi_1TestPayment".to_owned()),
            refund_at: None,
            currency: "usd".to_owned(),
            livemode: false,
        }
    }
}

pub fn charge(options: ChargeOptions) -> StripeCharge {
    let refunded = options.refunded.unwrap_or(options.amount);
    let object = json!({
        "id": options.id,
        "object": "charge",
        "amount": options.amount,
        "amount_captured": options.amount,
        "amount_refunded": refunded,
        "captured": true,
        "currency": options.currency,
        "customer": "cus_TestCustomer1",
        "livemode": options.livemode,
        "paid": true,
        "payment_intent": options.pi,
        "refunded": refunded >= options.amount,
        "status": "succeeded",
        "invoice": options.invoice,
        "refunds": {
            "object": "list",
            "data": [{
                "id": "re_1Test",
                "object": "refund",
                "amount": refunded,
                "created": secs(options.refund_at.unwrap_or_else(t0)),
                "status": "succeeded",
            }],
            "has_more": false,
        },
    });
    serde_json::from_value(object).expect("a Stripe charge")
}

pub fn event(event_type: &str, object: Value) -> StripeEvent {
    event_at(event_type, object, t0(), false)
}

pub fn event_at(
    event_type: &str,
    object: Value,
    created: DateTime<Utc>,
    livemode: bool,
) -> StripeEvent {
    let object = json!({
        "id": "evt_1Test",
        "object": "event",
        "api_version": "2024-06-20",
        "created": secs(created),
        "data": { "object": object },
        "livemode": livemode,
        "pending_webhooks": 1,
        "type": event_type,
    });
    serde_json::from_value(object).expect("a Stripe event")
}

pub fn connect_event(account: Option<&str>, event_type: &str, object: Value) -> StripeEvent {
    let mut event = event_at(event_type, object, t0(), true);
    event.account = account.map(str::to_owned);
    event
}

pub fn price_with_currency_options(mut price: StripePrice, options: &[(&str, i64)]) -> StripePrice {
    price.currency_options = Some(
        options
            .iter()
            .map(|(currency, amount)| {
                (
                    (*currency).to_owned(),
                    StripeCurrencyOption {
                        unit_amount: Some(*amount),
                    },
                )
            })
            .collect(),
    );
    price
}

pub fn api_error(kind: &str, message: &str) -> StripeApiError {
    match kind {
        "not_found" => StripeApiError::not_found(message),
        "invalid" => StripeApiError::invalid(message),
        "credentials" => StripeApiError::credentials(message),
        _ => StripeApiError::transient(message),
    }
}
