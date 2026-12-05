//! Ported from the mapping cases of `apps/server/test/stripe.test.ts` and
//! `apps/server/test/stripe-offers.test.ts`: Stripe objects become the verified purchase the
//! pipeline stores, with exact periods, trials, billing issues, refunds, offers, currencies and
//! sandbox mode.

mod support;

use chrono::{DateTime, Utc};
use fr_core::{OfferType, PeriodType, Store, SubscriptionCancelReason};
use fr_stores::stripe::{
    Catalog, MapContext, MapError, OfferFields, RegisterOn, StoredPeriod, StripeSubscription,
    VerifiedSubscription, from_minor, invoice_tax, map_checkout_one_time, map_subscription,
    offer_of_invoice, paid_tax,
};
use serde_json::json;
use support::stripe::{
    InvoiceOptions as Invoice, SessionItem, SessionOptions, SubOptions, at, catalog,
    checkout_session, invoice, price_annual, price_coins, price_lifetime, price_monthly,
    price_with_currency_options, subscription, t0, with_invoice,
};

fn context<'a>(
    catalog: &'a dyn Catalog,
    now: DateTime<Utc>,
    register_on: RegisterOn,
    stored: Option<&'a StoredPeriod>,
) -> MapContext<'a> {
    MapContext {
        catalog,
        now,
        register_on,
        stored,
    }
}

fn map(sub: &StripeSubscription, now: DateTime<Utc>) -> Result<VerifiedSubscription, MapError> {
    let catalog = catalog();
    map_subscription(sub, context(&catalog, now, RegisterOn::InvoicePaid, None))
}

#[test]
fn a_not_yet_paid_purchase_answers_5xx_and_an_invalid_one_400() {
    assert_eq!(MapError::FirstInvoiceUnpaid.rc_answer().status, 503);
    assert_eq!(MapError::FirstInvoiceUnpaid.rc_answer().code, 7101);
    assert_eq!(
        MapError::FirstInvoiceUnpaid.rc_answer().message,
        "The subscription's first invoice is not paid yet. Post it again once Stripe reports the payment."
    );
    assert!(MapError::CheckoutNotCompleted.rc_answer().status == 503);
    assert!(MapError::CheckoutPaymentIncomplete.rc_answer().status == 503);
    assert_eq!(MapError::NoItems.rc_answer().status, 400);
    assert_eq!(MapError::NoItems.rc_answer().code, 7103);
    assert_eq!(
        MapError::NoItems.rc_answer().message,
        "Stripe: The Stripe subscription has no items."
    );
}

#[test]
fn from_minor_reads_zero_three_and_two_decimal_currencies() {
    assert_eq!(
        [
            from_minor(1500, "kwd"),
            from_minor(1200, "JPY"),
            from_minor(999, "usd")
        ],
        [1.5, 1200.0, 9.99]
    );
}

#[test]
fn an_active_subscription_maps_to_the_verified_shape() {
    let inv = invoice(Invoice {
        id: "in_1First".to_owned(),
        // Keep the default subscription id.
        ..Invoice::default()
    });
    let sub = with_invoice(subscription(SubOptions::default()), &inv);
    let purchase = map(&sub, t0()).expect("maps");

    assert_eq!(purchase.store, Store::Stripe);
    assert_eq!(purchase.store_key, "sub_1TestSubscription");
    assert_eq!(purchase.product_identifier, "prod_ProMonthly");
    assert_eq!(purchase.product_plan_identifier, None);
    assert!(purchase.is_sandbox);
    assert_eq!(purchase.purchase_date, t0());
    assert_eq!(purchase.original_purchase_date, t0());
    assert_eq!(purchase.expires_date, Some(at(30)));
    assert_eq!(purchase.period_type, PeriodType::Normal);
    assert_eq!(purchase.store_transaction_id, "in_1First");
    assert_eq!(
        purchase.original_transaction_id.as_deref(),
        Some("sub_1TestSubscription")
    );
    let price = purchase.price.expect("a price");
    assert!((price.amount - 9.99).abs() < f64::EPSILON);
    assert_eq!(price.currency, "USD");
    assert_eq!(purchase.country_code.as_deref(), Some("US"));
    assert_eq!(
        purchase.auto_renew_product_id.as_deref(),
        Some("prod_ProMonthly")
    );
    assert_eq!(purchase.unsubscribe_detected_at, None);
    assert_eq!(purchase.billing_issues_detected_at, None);
    assert_eq!(purchase.grace_period_expires_date, None);
    assert_eq!(purchase.refunded_at, None);
    assert_eq!(purchase.cancel_reason, None);
    assert_eq!(purchase.offer_type, None);
}

#[test]
fn a_catalog_product_with_the_price_id_wins_over_the_product_id() {
    let inv = invoice(Invoice {
        amount: 7999,
        ..Invoice::default()
    });
    let sub = with_invoice(
        subscription(SubOptions {
            price: price_annual(),
            period_end: Some(at(365)),
            ..SubOptions::default()
        }),
        &inv,
    );
    let purchase = map(&sub, t0()).expect("maps");
    assert_eq!(purchase.product_identifier, "price_1PyAnnual");
}

#[test]
fn a_trial_is_a_trial_period_at_zero() {
    let inv = invoice(Invoice {
        amount: 0,
        ..Invoice::default()
    });
    let sub = with_invoice(
        subscription(SubOptions {
            status: "trialing".to_owned(),
            trial_end: Some(at(7)),
            period_end: Some(at(7)),
            ..SubOptions::default()
        }),
        &inv,
    );
    let purchase = map(&sub, t0()).expect("maps");
    assert_eq!(purchase.period_type, PeriodType::Trial);
    assert_eq!(purchase.expires_date, Some(at(7)));
    assert_eq!(purchase.price.as_ref().map(|price| price.amount), Some(0.0));
    assert_eq!(purchase.offer_type, Some(OfferType::FreeTrial));
}

#[test]
fn cancel_at_period_end_is_unsubscribe_with_access_to_the_end() {
    let inv = invoice(Invoice::default());
    let sub = with_invoice(
        subscription(SubOptions {
            cancel_at_period_end: true,
            canceled_at: Some(at(5)),
            cancel_reason: Some("cancellation_requested".to_owned()),
            ..SubOptions::default()
        }),
        &inv,
    );
    let purchase = map(&sub, at(5)).expect("maps");
    assert_eq!(purchase.unsubscribe_detected_at, Some(at(5)));
    assert_eq!(purchase.expires_date, Some(at(30)));
    assert_eq!(purchase.cancel_reason, None);

    // cancel_at caps the access end too.
    let sub = with_invoice(
        subscription(SubOptions {
            cancel_at_period_end: true,
            cancel_at: Some(at(10)),
            canceled_at: Some(at(5)),
            ..SubOptions::default()
        }),
        &inv,
    );
    let purchase = map(&sub, at(5)).expect("maps");
    assert_eq!(purchase.expires_date, Some(at(10)));
}

#[test]
fn past_due_is_a_billing_issue_with_grace_until_the_next_attempt() {
    let now = at(30) + chrono::Duration::hours(1);
    let inv = invoice(Invoice {
        id: "in_2".to_owned(),
        start: at(30),
        end: at(60),
        reason: Some("subscription_cycle".to_owned()),
        status: "open".to_owned(),
        next_attempt: Some(at(33)),
        ..Invoice::default()
    });
    let sub = with_invoice(
        subscription(SubOptions {
            period_start: Some(at(30)),
            period_end: Some(at(60)),
            status: "past_due".to_owned(),
            invoice: Some("in_2".to_owned()),
            ..SubOptions::default()
        }),
        &inv,
    );
    let purchase = map(&sub, now).expect("maps");
    assert_eq!(purchase.billing_issues_detected_at, Some(now));
    assert_eq!(purchase.unsubscribe_detected_at, Some(now));
    assert_eq!(
        purchase.cancel_reason,
        Some(SubscriptionCancelReason::BillingError)
    );
    assert_eq!(purchase.grace_period_expires_date, Some(at(33)));
    // Nobody paid the new period: the paid period is the one before, and access ends where it did.
    assert_eq!(purchase.expires_date, Some(at(30)));
    assert_eq!(purchase.store_transaction_id, "sub_1TestSubscription");
    assert_eq!(purchase.purchase_date, t0());
    assert!((purchase.price.as_ref().expect("a price").amount - 9.99).abs() < f64::EPSILON);
}

#[test]
fn an_unpaid_renewal_keeps_the_stored_paid_period() {
    let now = at(30) + chrono::Duration::hours(1);
    let inv = invoice(Invoice {
        id: "in_2".to_owned(),
        start: at(30),
        end: at(60),
        reason: Some("subscription_cycle".to_owned()),
        status: "open".to_owned(),
        next_attempt: Some(at(33)),
        ..Invoice::default()
    });
    let sub = with_invoice(
        subscription(SubOptions {
            period_start: Some(at(30)),
            period_end: Some(at(60)),
            status: "past_due".to_owned(),
            invoice: Some("in_2".to_owned()),
            ..SubOptions::default()
        }),
        &inv,
    );
    let stored = StoredPeriod {
        store_transaction_id: Some("in_1First".to_owned()),
        purchase_date: t0(),
        price: Some(fr_core::Price {
            amount: 9.99,
            currency: "USD".to_owned(),
            tax: None,
        }),
    };
    let catalog = catalog();
    let purchase = map_subscription(
        &sub,
        context(&catalog, now, RegisterOn::InvoicePaid, Some(&stored)),
    )
    .expect("maps");
    assert_eq!(purchase.store_transaction_id, "in_1First");
    assert_eq!(purchase.purchase_date, t0());
    assert_eq!(purchase.expires_date, Some(at(30)));
    assert!((purchase.price.as_ref().expect("a price").amount - 9.99).abs() < f64::EPSILON);
}

#[test]
fn unpaid_has_no_grace_period() {
    let now = at(34);
    let inv = invoice(Invoice {
        id: "in_2".to_owned(),
        start: at(30),
        end: at(60),
        reason: Some("subscription_cycle".to_owned()),
        status: "open".to_owned(),
        next_attempt: Some(at(33)),
        ..Invoice::default()
    });
    let sub = with_invoice(
        subscription(SubOptions {
            period_start: Some(at(30)),
            period_end: Some(at(60)),
            status: "unpaid".to_owned(),
            invoice: Some("in_2".to_owned()),
            ..SubOptions::default()
        }),
        &inv,
    );
    let purchase = map(&sub, now).expect("maps");
    assert_eq!(purchase.grace_period_expires_date, None);
    assert_eq!(
        purchase.cancel_reason,
        Some(SubscriptionCancelReason::BillingError)
    );
    assert_eq!(purchase.expires_date, Some(at(30)));
}

#[test]
fn a_canceled_subscription_ends_at_ended_at() {
    let inv = invoice(Invoice::default());
    let sub = with_invoice(
        subscription(SubOptions {
            status: "canceled".to_owned(),
            canceled_at: Some(at(10)),
            ended_at: Some(at(10)),
            cancel_reason: Some("payment_failed".to_owned()),
            ..SubOptions::default()
        }),
        &inv,
    );
    let purchase = map(&sub, at(10)).expect("maps");
    assert_eq!(purchase.expires_date, Some(at(10)));
    assert_eq!(purchase.unsubscribe_detected_at, Some(at(10)));
    assert_eq!(purchase.billing_issues_detected_at, Some(at(10)));
    assert_eq!(
        purchase.cancel_reason,
        Some(SubscriptionCancelReason::BillingError)
    );
}

#[test]
fn a_paused_subscription_ends_access_now_and_a_collection_pause_resumes_later() {
    let inv = invoice(Invoice::default());
    let paused = with_invoice(
        subscription(SubOptions {
            status: "paused".to_owned(),
            ..SubOptions::default()
        }),
        &inv,
    );
    let purchase = map(&paused, at(3)).expect("maps");
    assert_eq!(purchase.expires_date, Some(at(3)));

    let resumed = with_invoice(
        subscription(SubOptions {
            pause: Some(fr_stores::stripe::StripePauseCollection {
                behavior: Some("void".to_owned()),
                resumes_at: Some(at(90).timestamp()),
            }),
            ..SubOptions::default()
        }),
        &inv,
    );
    let purchase = map(&resumed, at(3)).expect("maps");
    assert_eq!(purchase.auto_resume_date, Some(at(90)));
}

#[test]
fn a_proration_invoice_is_not_a_new_period() {
    let inv = invoice(Invoice {
        id: "in_prorate".to_owned(),
        start: at(10),
        end: at(10),
        reason: Some("subscription_update".to_owned()),
        amount: 5332,
        ..Invoice::default()
    });
    let sub = with_invoice(
        subscription(SubOptions {
            price: price_annual(),
            invoice: Some("in_prorate".to_owned()),
            ..SubOptions::default()
        }),
        &inv,
    );
    let stored = StoredPeriod {
        store_transaction_id: Some("in_1First".to_owned()),
        purchase_date: t0(),
        price: Some(fr_core::Price {
            amount: 9.99,
            currency: "USD".to_owned(),
            tax: None,
        }),
    };
    let catalog = catalog();
    let purchase = map_subscription(
        &sub,
        context(&catalog, at(10), RegisterOn::InvoicePaid, Some(&stored)),
    )
    .expect("maps");
    assert_eq!(purchase.store_transaction_id, "in_1First");
    assert_eq!(purchase.expires_date, Some(at(30)));
    assert!((purchase.price.as_ref().expect("a price").amount - 9.99).abs() < f64::EPSILON);
}

#[test]
fn basil_shapes_read_the_item_period_and_the_invoice_parent() {
    let inv = invoice(Invoice {
        id: "in_b1".to_owned(),
        basil: true,
        ..Invoice::default()
    });
    let sub = with_invoice(
        subscription(SubOptions {
            invoice: Some("in_b1".to_owned()),
            basil: true,
            ..SubOptions::default()
        }),
        &inv,
    );
    let purchase = map(&sub, t0()).expect("maps");
    assert_eq!(purchase.expires_date, Some(at(30)));
    assert_eq!(purchase.store_transaction_id, "in_b1");

    let renewal = invoice(Invoice {
        id: "in_b2".to_owned(),
        start: at(30),
        end: at(60),
        reason: Some("subscription_cycle".to_owned()),
        basil: true,
        ..Invoice::default()
    });
    let sub = with_invoice(
        subscription(SubOptions {
            invoice: Some("in_b2".to_owned()),
            period_start: Some(at(30)),
            period_end: Some(at(60)),
            basil: true,
            ..SubOptions::default()
        }),
        &renewal,
    );
    let purchase = map(&sub, at(30)).expect("maps");
    assert_eq!(purchase.store_transaction_id, "in_b2");
    assert_eq!(purchase.expires_date, Some(at(60)));
}

#[test]
fn the_list_price_is_in_the_subscriptions_currency() {
    let multi = price_with_currency_options(price_monthly(), &[("usd", 999), ("eur", 899)]);
    let sub = subscription(SubOptions {
        price: multi,
        invoice: None,
        currency: Some("eur".to_owned()),
        ..SubOptions::default()
    });
    let purchase = map(&sub, t0()).expect("maps");
    let price = purchase.price.expect("a price");
    assert!((price.amount - 8.99).abs() < f64::EPSILON);
    assert_eq!(price.currency, "EUR");

    // No currency option: the price's own currency labels its own amount.
    let sub = subscription(SubOptions {
        price: price_monthly(),
        invoice: None,
        currency: Some("eur".to_owned()),
        ..SubOptions::default()
    });
    let purchase = map(&sub, t0()).expect("maps");
    let price = purchase.price.expect("a price");
    assert!((price.amount - 9.99).abs() < f64::EPSILON);
    assert_eq!(price.currency, "USD");
}

#[test]
fn tax_is_inside_the_price_and_shrinks_with_a_partial_payment() {
    let inv = invoice(Invoice {
        total_taxes: Some(vec![150]),
        ..Invoice::default()
    });
    let sub = with_invoice(subscription(SubOptions::default()), &inv);
    let purchase = map(&sub, t0()).expect("maps");
    let price = purchase.price.expect("a price");
    assert!((price.amount - 9.99).abs() < f64::EPSILON);
    assert!((price.tax.expect("tax") - 1.5).abs() < f64::EPSILON);

    // A credit balance pays less than the total: the tax shrinks in proportion.
    let inv = invoice(Invoice {
        amount: 999,
        amount_paid: Some(500),
        total_taxes: Some(vec![150]),
        ..Invoice::default()
    });
    let sub = with_invoice(subscription(SubOptions::default()), &inv);
    let purchase = map(&sub, t0()).expect("maps");
    let price = purchase.price.expect("a price");
    assert!((price.amount - 5.0).abs() < f64::EPSILON);
    assert!((price.tax.expect("tax") - 0.75).abs() < f64::EPSILON);

    assert_eq!(invoice_tax(&inv), Some(150));
    assert_eq!(paid_tax(&inv, 500), Some(75));
    // Older shapes: `tax`, then total − total_excluding_tax.
    let old = invoice(Invoice {
        tax: Some(120),
        ..Invoice::default()
    });
    assert_eq!(invoice_tax(&old), Some(120));
    let computed = invoice(Invoice {
        total_excluding_tax: Some(800),
        ..Invoice::default()
    });
    assert_eq!(invoice_tax(&computed), Some(199));
}

#[test]
fn a_checkout_payment_mode_makes_one_purchase_per_item_keyed_by_the_payment_intent() {
    let mut coins = SessionItem::new(price_coins(), 1200);
    coins.currency = Some("jpy".to_owned());
    let session = checkout_session(SessionOptions {
        id: "cs_test_pay".to_owned(),
        items: vec![coins.clone()],
        ..SessionOptions::default()
    });
    let catalog = catalog();
    let purchases = map_checkout_one_time(&session, &catalog, t0()).expect("maps");
    assert_eq!(purchases.len(), 1);
    let purchase = &purchases[0];
    assert_eq!(purchase.store, Store::Stripe);
    assert_eq!(purchase.product_identifier, "prod_Coins");
    assert_eq!(purchase.store_transaction_id, "pi_1TestPayment");
    assert!(purchase.is_sandbox);
    assert!(purchase.is_consumable);
    assert_eq!(purchase.purchase_date, t0());
    let price = purchase.price.as_ref().expect("a price");
    // JPY is a zero-decimal currency: 1200 is ¥1,200.
    assert_eq!(price.amount, 1200.0);
    assert_eq!(price.currency, "JPY");
    assert_eq!(purchase.country_code.as_deref(), Some("JP"));

    let session = checkout_session(SessionOptions {
        id: "cs_two".to_owned(),
        items: vec![coins, SessionItem::new(price_coins(), 600)],
        ..SessionOptions::default()
    });
    let purchases = map_checkout_one_time(&session, &catalog, t0()).expect("maps");
    assert_eq!(purchases[0].store_transaction_id, "pi_1TestPayment");
    assert_eq!(purchases[1].store_transaction_id, "pi_1TestPayment:1");
}

#[test]
fn checkout_errors_and_the_price_id_fallback() {
    let catalog = catalog();
    let empty = checkout_session(SessionOptions {
        items: Vec::new(),
        ..SessionOptions::default()
    });
    assert_eq!(
        map_checkout_one_time(&empty, &catalog, t0()),
        Err(MapError::NoLineItems)
    );

    // Neither the price id nor the product id is in the catalog: the product id still names it.
    let session = checkout_session(SessionOptions {
        items: vec![SessionItem::new(price_lifetime(), 4999)],
        ..SessionOptions::default()
    });
    let purchases = map_checkout_one_time(&session, &catalog, t0()).expect("maps");
    assert_eq!(purchases[0].product_identifier, "prod_Lifetime");
    assert!(!purchases[0].is_consumable);

    let expired = subscription(SubOptions {
        status: "incomplete_expired".to_owned(),
        ..SubOptions::default()
    });
    assert_eq!(map(&expired, t0()), Err(MapError::IncompleteExpired));
}

#[test]
fn an_incomplete_subscription_waits_for_a_paid_invoice_unless_invoice_created_counts() {
    let inv = invoice(Invoice {
        id: "in_open".to_owned(),
        status: "open".to_owned(),
        ..Invoice::default()
    });
    let sub = with_invoice(
        subscription(SubOptions {
            status: "incomplete".to_owned(),
            invoice: Some("in_open".to_owned()),
            ..SubOptions::default()
        }),
        &inv,
    );
    let catalog = catalog();
    assert_eq!(
        map_subscription(&sub, context(&catalog, t0(), RegisterOn::InvoicePaid, None)),
        Err(MapError::FirstInvoiceUnpaid)
    );
    let purchase = map_subscription(
        &sub,
        context(&catalog, t0(), RegisterOn::InvoiceCreated, None),
    )
    .expect("counts what is due");
    assert_eq!(purchase.store_transaction_id, "in_open");
    assert!((purchase.price.as_ref().expect("a price").amount - 9.99).abs() < f64::EPSILON);

    let open = invoice(Invoice {
        id: "in_open".to_owned(),
        status: "open".to_owned(),
        ..Invoice::default()
    });
    assert_eq!(
        map_subscription(
            &sub,
            context(&catalog, t0(), RegisterOn::InvoiceCreated, None)
        )
        .expect("maps")
        .store_transaction_id,
        open.id
    );
}

#[test]
fn offer_types_match_the_offer_dimension() {
    // A trial is a free trial.
    assert_eq!(
        offer_of_invoice(true, None, false),
        OfferFields::set(Some(OfferType::FreeTrial), None)
    );
    // A full-price invoice is no offer (even with a zero discount line).
    let plain = invoice(Invoice::default());
    assert_eq!(
        offer_of_invoice(false, Some(&plain), false),
        OfferFields::set(None, None)
    );
    let zero = invoice(Invoice {
        total_discount_amounts: Some(vec![0]),
        ..Invoice::default()
    });
    assert_eq!(
        offer_of_invoice(false, Some(&zero), false),
        OfferFields::set(None, None)
    );
    // A coupon is a promotional offer; a redeemed promotion code is an offer code.
    let coupon = invoice(Invoice {
        discounts: Some(
            json!([{ "id": "di_1", "coupon": { "id": "SPRING" }, "promotion_code": null }]),
        ),
        total_discount_amounts: Some(vec![500]),
        ..Invoice::default()
    });
    assert_eq!(
        offer_of_invoice(false, Some(&coupon), false),
        OfferFields::set(Some(OfferType::Promotional), Some("SPRING".to_owned()))
    );
    let code = invoice(Invoice {
        discounts: Some(json!([{ "id": "di_1", "promotion_code": "promo_9" }])),
        total_discount_amounts: Some(vec![500]),
        ..Invoice::default()
    });
    assert_eq!(
        offer_of_invoice(false, Some(&code), false),
        OfferFields::set(Some(OfferType::OfferCode), Some("promo_9".to_owned()))
    );
    // An unexpanded discount is promotional with no coupon id.
    let unexpanded = invoice(Invoice {
        discounts: Some(json!(["di_1"])),
        ..Invoice::default()
    });
    assert_eq!(
        offer_of_invoice(false, Some(&unexpanded), false),
        OfferFields::set(Some(OfferType::Promotional), None)
    );
    // Not a new period: the stored offer stays.
    assert_eq!(offer_of_invoice(false, None, true), OfferFields::Keep);
}
