//! Ported from the sync and webhook cases of `apps/server/test/stripe.test.ts`: the decisions a
//! verified subscription, Checkout Session, refund or event leads to, with the database removed.

mod support;

use std::collections::BTreeMap;

use chrono::{DateTime, Duration, Utc};
use fr_core::{PeriodType, Price, Store};
use fr_stores::stripe::{
    CheckoutPlan, CheckoutSyncOptions, EventRoute, InvoiceRef, MapError, RefundMark, RefundPlan,
    RegisterOn, StoredOneTime, StoredSubscription, SubscriptionSyncOptions, SyncStatus,
    TokenContext, TokenKind, VerifiedPurchase, app_user_id_for, apply_refund, event_object_id,
    is_invoice_event, is_subscription_event, merge_one_time, merge_snapshot, offering_of,
    purchases_for_token, refund_at, route_event, sync_checkout_session, sync_subscription,
    token_kind, tracks_new_purchases,
};
use serde_json::{Value, json};
use support::stripe::{
    ChargeOptions, InvoiceOptions, SessionItem, SessionOptions, SubOptions, at, catalog, charge,
    checkout_session, event, event_at, invoice, price_coins, price_lifetime, subscription, t0,
    with_invoice,
};

fn price(amount: f64, currency: &str) -> Price {
    Price {
        amount,
        currency: currency.to_owned(),
        tax: None,
    }
}

fn stored_subscription(
    transaction: &str,
    purchase_date: DateTime<Utc>,
    price: Option<Price>,
    expires: Option<DateTime<Utc>>,
) -> StoredSubscription {
    StoredSubscription {
        store_transaction_id: Some(transaction.to_owned()),
        purchase_date,
        period_type: PeriodType::Normal,
        price,
        expires_date: expires,
        refunded_at: None,
        billing_issues_detected_at: None,
        unsubscribe_detected_at: None,
    }
}

fn subscription_options<'a>(
    credentials: &'a Value,
    now: DateTime<Utc>,
) -> SubscriptionSyncOptions<'a> {
    SubscriptionSyncOptions {
        register_on: RegisterOn::InvoicePaid,
        metadata: None,
        refund: None,
        credentials,
        now,
    }
}

fn active_subscription() -> fr_stores::stripe::StripeSubscription {
    let inv = invoice(InvoiceOptions::default());
    with_invoice(subscription(SubOptions::default()), &inv)
}

#[test]
fn an_app_user_id_comes_from_metadata_the_customer_id_or_nowhere() {
    let credentials = json!({});
    let metadata = BTreeMap::from([("app_user_id".to_owned(), "  web_user_1  ".to_owned())]);
    assert_eq!(
        app_user_id_for(&credentials, Some(&metadata), None).as_deref(),
        Some("web_user_1")
    );

    let credentials = json!({ "app_user_id_metadata_key": "uid" });
    let metadata = BTreeMap::from([("uid".to_owned(), "from_session".to_owned())]);
    assert_eq!(
        app_user_id_for(&credentials, Some(&metadata), None).as_deref(),
        Some("from_session")
    );

    let credentials = json!({ "app_user_id_source": "customer_id" });
    assert_eq!(
        app_user_id_for(&credentials, None, Some("cus_1")).as_deref(),
        Some("cus_1")
    );

    let credentials = json!({ "app_user_id_source": "anonymous" });
    assert_eq!(
        app_user_id_for(&credentials, Some(&metadata), Some("cus_1")),
        None
    );

    // Empty and too long values are trimmed then cut to 100 characters.
    let metadata = BTreeMap::from([("app_user_id".to_owned(), "x".repeat(150))]);
    assert_eq!(
        app_user_id_for(&json!({}), Some(&metadata), None)
            .expect("an id")
            .len(),
        100
    );
    let metadata = BTreeMap::from([("app_user_id".to_owned(), "   ".to_owned())]);
    assert_eq!(app_user_id_for(&json!({}), Some(&metadata), None), None);
}

#[test]
fn an_offering_is_only_read_from_a_hosted_checkout() {
    let meta = BTreeMap::from([
        ("fr_checkout".to_owned(), "wco_1".to_owned()),
        ("fr_offering".to_owned(), "pro".to_owned()),
    ]);
    assert_eq!(offering_of(Some(&meta)).as_deref(), Some("pro"));
    assert_eq!(
        offering_of(Some(&BTreeMap::from([(
            "fr_offering".to_owned(),
            "pro".to_owned()
        )]))),
        None
    );
    let empty_checkout = BTreeMap::from([
        ("fr_checkout".to_owned(), String::new()),
        ("fr_offering".to_owned(), "pro".to_owned()),
    ]);
    assert_eq!(offering_of(Some(&empty_checkout)), None);
    let long = BTreeMap::from([
        ("fr_checkout".to_owned(), "wco_1".to_owned()),
        ("fr_offering".to_owned(), "o".repeat(150)),
    ]);
    assert_eq!(offering_of(Some(&long)).expect("an offering").len(), 100);
    assert_eq!(offering_of(None), None);
}

#[test]
fn only_tracking_new_purchases_creates_a_customer() {
    assert!(tracks_new_purchases(
        &json!({ "track_new_purchases": true })
    ));
    assert!(!tracks_new_purchases(&json!({})));
    assert!(!tracks_new_purchases(
        &json!({ "track_new_purchases": "true" })
    ));
}

#[test]
fn a_snapshot_merges_with_the_stored_period() {
    let catalog = catalog();
    let next = fr_stores::stripe::map_subscription(
        &active_subscription(),
        fr_stores::stripe::MapContext {
            catalog: &catalog,
            now: t0(),
            register_on: RegisterOn::InvoicePaid,
            stored: None,
        },
    )
    .expect("maps");

    // The same period keeps its stored start, type and price.
    let stored = StoredSubscription {
        purchase_date: at(-1),
        period_type: PeriodType::Trial,
        price: Some(price(1.0, "USD")),
        ..stored_subscription("in_1First", t0(), None, Some(at(30)))
    };
    let merged = merge_snapshot(&next, &stored, t0());
    assert_eq!(merged.purchase_date, at(-1));
    assert_eq!(merged.period_type, PeriodType::Trial);
    assert_eq!(merged.price.as_ref().map(|price| price.amount), Some(1.0));

    // A stored zero is a placeholder: the paid amount replaces it.
    let mut placeholder = stored.clone();
    placeholder.price = Some(price(0.0, "USD"));
    placeholder.period_type = PeriodType::Normal;
    let merged = merge_snapshot(&next, &placeholder, t0());
    assert!((merged.price.as_ref().expect("a price").amount - 9.99).abs() < f64::EPSILON);

    // An access end already in the past stays where it was.
    let stored = StoredSubscription {
        period_type: PeriodType::Normal,
        price: Some(price(9.99, "USD")),
        ..stored_subscription("in_1First", t0(), None, Some(at(3)))
    };
    let mut moved = next.clone();
    moved.expires_date = Some(at(5));
    let merged = merge_snapshot(&moved, &stored, at(6));
    assert_eq!(merged.expires_date, Some(at(3)));

    // A refund stays, and its access end with it.
    let stored = StoredSubscription {
        refunded_at: Some(at(2)),
        ..stored_subscription("in_1First", t0(), Some(price(9.99, "USD")), Some(at(30)))
    };
    let merged = merge_snapshot(&next, &stored, at(3));
    assert_eq!(merged.refunded_at, Some(at(2)));
    assert_eq!(merged.expires_date, Some(at(2)));

    // A renewal without a price costs what the last period cost.
    let mut unpriced = next.clone();
    unpriced.store_transaction_id = "in_2".to_owned();
    unpriced.price = None;
    let stored = stored_subscription("in_1First", t0(), Some(price(7.0, "USD")), Some(at(30)));
    let merged = merge_snapshot(&unpriced, &stored, at(31));
    assert_eq!(merged.price.as_ref().map(|price| price.amount), Some(7.0));

    // The first billing issue and cancellation dates win.
    let mut detected = next.clone();
    detected.billing_issues_detected_at = Some(at(4));
    detected.unsubscribe_detected_at = Some(at(4));
    let stored = StoredSubscription {
        billing_issues_detected_at: Some(at(2)),
        unsubscribe_detected_at: Some(at(2)),
        ..stored_subscription("in_1First", t0(), Some(price(9.99, "USD")), Some(at(30)))
    };
    let merged = merge_snapshot(&detected, &stored, at(4));
    assert_eq!(merged.billing_issues_detected_at, Some(at(2)));
    assert_eq!(merged.unsubscribe_detected_at, Some(at(2)));
}

#[test]
fn a_stored_one_time_purchase_keeps_its_date_price_and_refund() {
    let catalog = catalog();
    let session = checkout_session(SessionOptions {
        id: "cs_life".to_owned(),
        items: vec![SessionItem::new(price_lifetime(), 4999)],
        pi: Some("pi_1Life".to_owned()),
        ..SessionOptions::default()
    });
    let mut purchases =
        fr_stores::stripe::map_checkout_one_time(&session, &catalog, t0()).expect("maps");
    let stored = StoredOneTime {
        product_identifier: "prod_Lifetime".to_owned(),
        store_transaction_id: "pi_1Life".to_owned(),
        is_sandbox: true,
        is_consumable: false,
        purchase_date: at(1),
        refunded_at: Some(at(2)),
        price: Some(price(49.0, "USD")),
        country_code: Some("JP".to_owned()),
    };
    merge_one_time(&mut purchases[0], &stored);
    assert_eq!(purchases[0].purchase_date, at(1));
    assert_eq!(
        purchases[0].price.as_ref().map(|price| price.amount),
        Some(49.0)
    );
    assert_eq!(purchases[0].refunded_at, Some(at(2)));
}

#[test]
fn a_subscription_sync_attributes_a_tracked_purchase() {
    let sub = active_subscription();
    let catalog = catalog();

    // Tracking off: a webhook purchase is only applied when a customer already has the metadata id,
    // which the adapter knows; the decision itself names no customer.
    let credentials = json!({});
    let plan = sync_subscription(
        &sub,
        None,
        &subscription_options(&credentials, t0()),
        &catalog,
    )
    .expect("maps");
    assert_eq!(plan.app_user_hint, None);
    assert!(!plan.create_if_unknown);
    assert_eq!(plan.presented_offering_id, None);
    assert_eq!(plan.result(true).status, SyncStatus::Processed);
    assert_eq!(plan.result(true).sandbox, Some(true));
    assert_eq!(plan.result(false).status, SyncStatus::UnknownPurchase);

    // Tracking on: the metadata key names the customer.
    let credentials = json!({ "track_new_purchases": true });
    let plan = sync_subscription(
        &sub,
        None,
        &subscription_options(&credentials, t0()),
        &catalog,
    )
    .expect("maps");
    assert_eq!(plan.app_user_hint.as_deref(), Some("web_user_1"));
    assert!(plan.create_if_unknown);

    // The session's metadata is under the subscription's, and a custom key is used.
    let mut sub = sub.clone();
    sub.metadata = Some(BTreeMap::new());
    let session_meta = BTreeMap::from([("uid".to_owned(), "from_session".to_owned())]);
    let credentials = json!({ "track_new_purchases": true, "app_user_id_metadata_key": "uid" });
    let mut options = subscription_options(&credentials, t0());
    options.metadata = Some(&session_meta);
    let plan = sync_subscription(&sub, None, &options, &catalog).expect("maps");
    assert_eq!(plan.app_user_hint.as_deref(), Some("from_session"));

    // The customer id source ignores the metadata.
    let credentials = json!({ "track_new_purchases": true, "app_user_id_source": "customer_id" });
    let plan = sync_subscription(
        &sub,
        None,
        &subscription_options(&credentials, t0()),
        &catalog,
    )
    .expect("maps");
    assert_eq!(plan.app_user_hint.as_deref(), Some("cus_TestCustomer1"));

    // Anonymous tracking creates a customer but names none.
    let credentials = json!({ "track_new_purchases": true, "app_user_id_source": "anonymous" });
    let plan = sync_subscription(
        &sub,
        None,
        &subscription_options(&credentials, t0()),
        &catalog,
    )
    .expect("maps");
    assert_eq!(plan.app_user_hint, None);
    assert!(plan.create_if_unknown);
}

#[test]
fn a_hosted_checkout_subscription_names_its_user_and_offering() {
    let mut sub = active_subscription();
    sub.metadata = Some(BTreeMap::from([
        ("fr_app_user_id".to_owned(), "web_user_9".to_owned()),
        ("fr_checkout".to_owned(), "wco_1".to_owned()),
        ("fr_offering".to_owned(), "pro".to_owned()),
    ]));
    let catalog = catalog();
    let credentials = json!({});
    let plan = sync_subscription(
        &sub,
        None,
        &subscription_options(&credentials, t0()),
        &catalog,
    )
    .expect("maps");
    assert_eq!(plan.app_user_hint.as_deref(), Some("web_user_9"));
    assert!(plan.create_if_unknown);
    assert_eq!(plan.presented_offering_id.as_deref(), Some("pro"));
}

#[test]
fn a_refund_marks_the_period_the_invoice_paid() {
    let sub = active_subscription();
    let catalog = catalog();
    let credentials = json!({});
    let stored = stored_subscription("in_1First", t0(), Some(price(9.99, "USD")), Some(at(30)));
    let refund = RefundMark {
        invoice_id: "in_1First".to_owned(),
        at: at(2),
    };
    let mut options = subscription_options(&credentials, at(2));
    options.refund = Some(&refund);
    let plan = sync_subscription(&sub, Some(&stored), &options, &catalog).expect("maps");
    assert_eq!(plan.purchase.refunded_at, Some(at(2)));
    assert_eq!(plan.purchase.expires_date, Some(at(2)));
    assert_eq!(plan.purchase.grace_period_expires_date, None);

    // A refund of another invoice leaves this period alone.
    let other = RefundMark {
        invoice_id: "in_other".to_owned(),
        at: at(2),
    };
    let mut options = subscription_options(&credentials, at(2));
    options.refund = Some(&other);
    let plan = sync_subscription(&sub, Some(&stored), &options, &catalog).expect("maps");
    assert_eq!(plan.purchase.refunded_at, None);
}

#[test]
fn an_unpaid_renewal_keeps_the_stored_period_in_the_plan() {
    let inv = invoice(InvoiceOptions {
        id: "in_2".to_owned(),
        start: at(30),
        end: at(60),
        reason: Some("subscription_cycle".to_owned()),
        status: "open".to_owned(),
        next_attempt: Some(at(33)),
        ..InvoiceOptions::default()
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
    let catalog = catalog();
    let credentials = json!({});
    let stored = stored_subscription("in_1First", t0(), Some(price(9.99, "USD")), Some(at(30)));
    let plan = sync_subscription(
        &sub,
        Some(&stored),
        &subscription_options(&credentials, at(30) + Duration::hours(1)),
        &catalog,
    )
    .expect("maps");
    assert_eq!(plan.purchase.store_transaction_id, "in_1First");
    assert_eq!(plan.purchase.purchase_date, t0());
    assert_eq!(plan.purchase.expires_date, Some(at(30)));
    assert_eq!(plan.purchase.grace_period_expires_date, Some(at(33)));
    assert!((plan.purchase.price.as_ref().expect("a price").amount - 9.99).abs() < f64::EPSILON);
}

#[test]
fn a_checkout_session_routes_its_subscription_or_its_purchases() {
    let catalog = catalog();
    let credentials = json!({});
    let stored: Vec<StoredOneTime> = Vec::new();
    let options = CheckoutSyncOptions {
        credentials: &credentials,
        stored: &stored,
        now: t0(),
    };

    let session = checkout_session(SessionOptions {
        id: "cs_test_sub".to_owned(),
        mode: "subscription".to_owned(),
        sub: Some("sub_1TestSubscription".to_owned()),
        ..SessionOptions::default()
    });
    assert_eq!(
        sync_checkout_session(&session, &options, &catalog).expect("maps"),
        CheckoutPlan::Subscription {
            subscription_id: "sub_1TestSubscription".to_owned(),
            metadata: session.metadata.clone(),
        }
    );

    let open = checkout_session(SessionOptions {
        status: "open".to_owned(),
        payment_status: "unpaid".to_owned(),
        ..SessionOptions::default()
    });
    assert_eq!(
        sync_checkout_session(&open, &options, &catalog).expect("maps"),
        CheckoutPlan::Ignored {
            sandbox: Some(true)
        }
    );

    let unpaid = checkout_session(SessionOptions {
        payment_status: "unpaid".to_owned(),
        ..SessionOptions::default()
    });
    assert_eq!(
        sync_checkout_session(&unpaid, &options, &catalog).expect("maps"),
        CheckoutPlan::Ignored {
            sandbox: Some(true)
        }
    );

    let setup = checkout_session(SessionOptions {
        mode: "setup".to_owned(),
        ..SessionOptions::default()
    });
    assert_eq!(
        sync_checkout_session(&setup, &options, &catalog).expect("maps"),
        CheckoutPlan::Ignored {
            sandbox: Some(true)
        }
    );

    let mut coins = SessionItem::new(price_coins(), 1200);
    coins.currency = Some("jpy".to_owned());
    let payment = checkout_session(SessionOptions {
        id: "cs_test_pay".to_owned(),
        items: vec![coins],
        ..SessionOptions::default()
    });
    let plan = sync_checkout_session(&payment, &options, &catalog).expect("maps");
    match plan {
        CheckoutPlan::Purchases {
            purchases,
            create_if_unknown,
            app_user_hint,
            presented_offering_id,
        } => {
            assert_eq!(purchases.len(), 1);
            assert_eq!(purchases[0].store_transaction_id, "pi_1TestPayment");
            assert!(!create_if_unknown);
            assert_eq!(app_user_hint, None);
            assert_eq!(presented_offering_id, None);
        }
        other => panic!("expected purchases, got {other:?}"),
    }
}

#[test]
fn checkout_purchases_use_tracking_and_the_stored_row() {
    let catalog = catalog();
    let credentials = json!({ "track_new_purchases": true });
    let stored = vec![StoredOneTime {
        product_identifier: "prod_Lifetime".to_owned(),
        store_transaction_id: "pi_1Life".to_owned(),
        is_sandbox: true,
        is_consumable: false,
        purchase_date: at(1),
        refunded_at: Some(at(2)),
        price: Some(price(49.0, "USD")),
        country_code: Some("US".to_owned()),
    }];
    let options = CheckoutSyncOptions {
        credentials: &credentials,
        stored: &stored,
        now: t0(),
    };
    let session = checkout_session(SessionOptions {
        id: "cs_life".to_owned(),
        items: vec![SessionItem::new(price_lifetime(), 4999)],
        pi: Some("pi_1Life".to_owned()),
        ..SessionOptions::default()
    });
    match sync_checkout_session(&session, &options, &catalog).expect("maps") {
        CheckoutPlan::Purchases {
            purchases,
            create_if_unknown,
            app_user_hint,
            ..
        } => {
            assert!(create_if_unknown);
            assert_eq!(app_user_hint.as_deref(), Some("web_user_1"));
            assert_eq!(purchases[0].purchase_date, at(1));
            assert_eq!(purchases[0].refunded_at, Some(at(2)));
            assert_eq!(
                purchases[0].price.as_ref().map(|price| price.amount),
                Some(49.0)
            );
        }
        other => panic!("expected purchases, got {other:?}"),
    }
}

#[test]
fn a_receipt_token_is_a_subscription_or_a_checkout_session() {
    assert_eq!(
        token_kind("sub_1").expect("a subscription"),
        TokenKind::Subscription
    );
    assert_eq!(
        token_kind(" cs_1 ").expect("a session"),
        TokenKind::CheckoutSession
    );
    assert_eq!(token_kind("pi_1"), Err(MapError::BadToken));
    assert_eq!(token_kind(""), Err(MapError::BadToken));
}

#[test]
fn a_subscription_token_maps_with_its_metadata_and_customer() {
    let catalog = catalog();
    let sub = active_subscription();
    let context = TokenContext {
        catalog: &catalog,
        register_on: RegisterOn::InvoicePaid,
        now: t0(),
        stored: None,
    };
    let purchases =
        purchases_for_token(TokenKind::Subscription, Some(&sub), None, context).expect("maps");
    assert_eq!(purchases.purchases.len(), 1);
    assert!(matches!(
        purchases.purchases[0],
        VerifiedPurchase::Subscription(_)
    ));
    assert_eq!(
        purchases.metadata.get("app_user_id").map(String::as_str),
        Some("web_user_1")
    );
    assert_eq!(purchases.customer.as_deref(), Some("cus_TestCustomer1"));
}

#[test]
fn a_checkout_token_reads_its_subscription_or_its_one_time_items() {
    let catalog = catalog();
    let mut sub = active_subscription();
    sub.metadata = Some(BTreeMap::from([(
        "app_user_id".to_owned(),
        "from_subscription".to_owned(),
    )]));
    let mut session = checkout_session(SessionOptions {
        id: "cs_test_sub".to_owned(),
        mode: "subscription".to_owned(),
        sub: Some("sub_1TestSubscription".to_owned()),
        metadata: BTreeMap::from([("app_user_id".to_owned(), "from_session".to_owned())]),
        ..SessionOptions::default()
    });
    session.subscription = Some(fr_stores::stripe::Expandable::Object(sub.clone()));

    let context = TokenContext {
        catalog: &catalog,
        register_on: RegisterOn::InvoicePaid,
        now: t0(),
        stored: None,
    };
    let purchases = purchases_for_token(
        TokenKind::CheckoutSession,
        Some(&sub),
        Some(&session),
        context,
    )
    .expect("maps");
    assert_eq!(purchases.purchases.len(), 1);
    // The subscription's metadata wins over the session's.
    assert_eq!(
        purchases.metadata.get("app_user_id").map(String::as_str),
        Some("from_subscription")
    );
    assert_eq!(purchases.customer.as_deref(), Some("cus_TestCustomer1"));

    let mut coins = SessionItem::new(price_coins(), 1200);
    coins.currency = Some("jpy".to_owned());
    let session = checkout_session(SessionOptions {
        id: "cs_test_pay".to_owned(),
        items: vec![coins],
        ..SessionOptions::default()
    });
    let purchases = purchases_for_token(TokenKind::CheckoutSession, None, Some(&session), context)
        .expect("maps");
    assert!(matches!(
        purchases.purchases[0],
        VerifiedPurchase::NonSubscription(_)
    ));
}

#[test]
fn checkout_token_errors_are_the_type_scripts() {
    let catalog = catalog();
    let context = TokenContext {
        catalog: &catalog,
        register_on: RegisterOn::InvoicePaid,
        now: t0(),
        stored: None,
    };
    let expired = checkout_session(SessionOptions {
        status: "expired".to_owned(),
        payment_status: "unpaid".to_owned(),
        ..SessionOptions::default()
    });
    assert_eq!(
        purchases_for_token(TokenKind::CheckoutSession, None, Some(&expired), context),
        Err(MapError::CheckoutExpired)
    );
    let open = checkout_session(SessionOptions {
        status: "open".to_owned(),
        payment_status: "unpaid".to_owned(),
        ..SessionOptions::default()
    });
    assert_eq!(
        purchases_for_token(TokenKind::CheckoutSession, None, Some(&open), context),
        Err(MapError::CheckoutNotCompleted)
    );
    let unpaid = checkout_session(SessionOptions {
        payment_status: "unpaid".to_owned(),
        ..SessionOptions::default()
    });
    assert_eq!(
        purchases_for_token(TokenKind::CheckoutSession, None, Some(&unpaid), context),
        Err(MapError::CheckoutPaymentIncomplete)
    );
    let setup = checkout_session(SessionOptions {
        mode: "setup".to_owned(),
        ..SessionOptions::default()
    });
    assert_eq!(
        purchases_for_token(TokenKind::CheckoutSession, None, Some(&setup), context),
        Err(MapError::NotAPurchase("setup".to_owned()))
    );
    let no_sub = checkout_session(SessionOptions {
        mode: "subscription".to_owned(),
        sub: None,
        ..SessionOptions::default()
    });
    assert_eq!(
        purchases_for_token(TokenKind::CheckoutSession, None, Some(&no_sub), context),
        Err(MapError::CheckoutWithoutSubscription)
    );
    assert_eq!(
        purchases_for_token(TokenKind::Subscription, None, None, context),
        Err(MapError::BadToken)
    );
}

#[test]
fn a_partial_refund_leaves_the_purchase_in_place() {
    let partial = charge(ChargeOptions {
        amount: 999,
        refunded: Some(500),
        invoice: Some("in_1First".to_owned()),
        ..ChargeOptions::default()
    });
    assert_eq!(
        apply_refund(&partial, InvoiceRef::Unfetched, None, t0(), t0()),
        RefundPlan::Ignored {
            sandbox: Some(true)
        }
    );
}

#[test]
fn a_full_refund_reads_the_invoice_then_marks_the_subscription_period() {
    let charge = charge(ChargeOptions {
        amount: 999,
        invoice: Some("in_1First".to_owned()),
        ..ChargeOptions::default()
    });
    assert_eq!(
        apply_refund(&charge, InvoiceRef::Unfetched, None, t0(), t0()),
        RefundPlan::FetchInvoice {
            invoice_id: "in_1First".to_owned(),
            refund_at: t0(),
        }
    );
    let inv = invoice(InvoiceOptions::default());
    assert_eq!(
        apply_refund(&charge, InvoiceRef::Found(&inv), None, t0(), t0()),
        RefundPlan::SyncSubscription {
            subscription_id: "sub_1TestSubscription".to_owned(),
            invoice_id: "in_1First".to_owned(),
            refund_at: t0(),
        }
    );
}

#[test]
fn a_charge_naming_an_invoice_stripe_no_longer_knows_is_an_error() {
    let charge = charge(ChargeOptions {
        amount: 999,
        invoice: Some("in_gone".to_owned()),
        ..ChargeOptions::default()
    });
    assert_eq!(
        apply_refund(&charge, InvoiceRef::None, None, t0(), t0()),
        RefundPlan::MissingInvoice {
            invoice_id: "in_gone".to_owned(),
        }
    );
}

#[test]
fn a_one_time_refund_is_found_through_its_payment_intent() {
    let refunded_charge = charge(ChargeOptions {
        amount: 4999,
        pi: Some("pi_1Life".to_owned()),
        invoice: None,
        refund_at: Some(at(1)),
        ..ChargeOptions::default()
    });
    assert_eq!(
        apply_refund(&refunded_charge, InvoiceRef::Unfetched, None, t0(), at(2)),
        RefundPlan::LookupInvoice {
            payment_intent: "pi_1Life".to_owned(),
            refund_at: at(1),
        }
    );
    let stored = StoredOneTime {
        product_identifier: "prod_Lifetime".to_owned(),
        store_transaction_id: "pi_1Life".to_owned(),
        is_sandbox: true,
        is_consumable: false,
        purchase_date: t0(),
        refunded_at: None,
        price: Some(price(49.99, "USD")),
        country_code: Some("US".to_owned()),
    };
    match apply_refund(
        &refunded_charge,
        InvoiceRef::None,
        Some(&stored),
        t0(),
        at(2),
    ) {
        RefundPlan::ApplyOneTime { purchase } => {
            assert_eq!(purchase.store_transaction_id, "pi_1Life");
            assert_eq!(purchase.refunded_at, Some(at(1)));
            assert_eq!(
                purchase.price.as_ref().map(|price| price.amount),
                Some(49.99)
            );
        }
        other => panic!("expected a one-time purchase, got {other:?}"),
    }
    assert_eq!(
        apply_refund(&refunded_charge, InvoiceRef::None, None, t0(), at(2)),
        RefundPlan::UnknownPurchase
    );
    // No PaymentIntent: nothing can match.
    let bare = charge(ChargeOptions {
        pi: None,
        invoice: None,
        ..ChargeOptions::default()
    });
    assert_eq!(
        apply_refund(&bare, InvoiceRef::Unfetched, None, t0(), t0()),
        RefundPlan::Ignored { sandbox: None }
    );
}

#[test]
fn the_refund_moment_is_the_refund_or_the_event_capped_at_now() {
    let later = charge(ChargeOptions {
        refund_at: Some(at(5)),
        ..ChargeOptions::default()
    });
    assert_eq!(refund_at(&later, t0(), at(2)), at(2));
    let earlier = charge(ChargeOptions {
        refund_at: Some(at(1)),
        ..ChargeOptions::default()
    });
    assert_eq!(refund_at(&earlier, t0(), at(2)), at(1));
    let mut no_refunds = earlier.clone();
    no_refunds.refunds = None;
    assert_eq!(refund_at(&no_refunds, at(1), at(2)), at(1));
}

#[test]
fn a_full_refund_without_a_refunded_flag_still_counts() {
    let mut charge = charge(ChargeOptions {
        amount: 999,
        ..ChargeOptions::default()
    });
    charge.refunded = false;
    charge.amount_refunded = 999;
    assert!(fr_stores::stripe::is_full_refund(&charge));
    charge.amount_refunded = 500;
    assert!(!fr_stores::stripe::is_full_refund(&charge));
}

#[test]
fn events_route_to_the_state_they_change() {
    let sub = subscription(SubOptions::default());
    let event_value = serde_json::to_value(&sub).expect("a subscription");
    assert_eq!(
        route_event(&event("customer.subscription.updated", event_value.clone())),
        EventRoute::SyncSubscription("sub_1TestSubscription".to_owned())
    );
    assert_eq!(
        route_event(&event(
            "customer.subscription.pending_update_expired",
            event_value
        )),
        EventRoute::SyncSubscription("sub_1TestSubscription".to_owned())
    );

    let inv = invoice(InvoiceOptions::default());
    let inv_value = serde_json::to_value(&inv).expect("an invoice");
    assert_eq!(
        route_event(&event("invoice.paid", inv_value.clone())),
        EventRoute::SyncSubscription("sub_1TestSubscription".to_owned())
    );
    let basil = invoice(InvoiceOptions {
        basil: true,
        ..InvoiceOptions::default()
    });
    assert_eq!(
        route_event(&event(
            "invoice.payment_succeeded",
            serde_json::to_value(&basil).expect("an invoice")
        )),
        EventRoute::SyncSubscription("sub_1TestSubscription".to_owned())
    );
    // An invoice event without a subscription is ignored, with the event's mode.
    assert_eq!(
        route_event(&event_at(
            "invoice.payment_failed",
            json!({ "id": "in_1" }),
            t0(),
            false
        )),
        EventRoute::Ignored { sandbox: true }
    );

    assert_eq!(
        route_event(&event(
            "checkout.session.completed",
            json!({ "id": "cs_1" })
        )),
        EventRoute::SyncCheckoutSession("cs_1".to_owned())
    );
    assert_eq!(
        route_event(&event(
            "checkout.session.async_payment_succeeded",
            json!({ "id": "cs_2" })
        )),
        EventRoute::SyncCheckoutSession("cs_2".to_owned())
    );
    assert_eq!(
        route_event(&event("charge.refunded", json!({ "id": "ch_1" }))),
        EventRoute::Refund
    );
    assert_eq!(
        route_event(&event("customer.created", json!({ "id": "cus_1" }))),
        EventRoute::Ignored { sandbox: true }
    );
    assert_eq!(
        route_event(&event("customer.subscription.updated", json!({}))),
        EventRoute::Ignored { sandbox: true }
    );
}

#[test]
fn the_event_sets_are_the_type_scripts() {
    for event_type in [
        "customer.subscription.created",
        "customer.subscription.updated",
        "customer.subscription.deleted",
        "customer.subscription.paused",
        "customer.subscription.resumed",
        "customer.subscription.trial_will_end",
        "customer.subscription.pending_update_applied",
        "customer.subscription.pending_update_expired",
    ] {
        assert!(is_subscription_event(event_type), "{event_type}");
    }
    for event_type in [
        "invoice.updated",
        "invoice.paid",
        "invoice.payment_succeeded",
        "invoice.payment_failed",
        "invoice.marked_uncollectible",
        "invoice.voided",
    ] {
        assert!(is_invoice_event(event_type), "{event_type}");
    }
    assert!(!is_subscription_event("invoice.paid"));
    assert!(!is_invoice_event("checkout.session.completed"));
}

#[test]
fn the_event_object_id_is_the_notification_subtype() {
    let completed = event("checkout.session.completed", json!({ "id": "cs_1" }));
    assert_eq!(event_object_id(&completed), Some("cs_1"));
    let refunded = event("charge.refunded", json!({}));
    assert_eq!(event_object_id(&refunded), None);
}

#[test]
fn a_receipt_token_subscription_uses_the_register_on_setting() {
    let inv = invoice(InvoiceOptions {
        id: "in_open".to_owned(),
        status: "open".to_owned(),
        ..InvoiceOptions::default()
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
        purchases_for_token(
            TokenKind::Subscription,
            Some(&sub),
            None,
            TokenContext {
                catalog: &catalog,
                register_on: RegisterOn::InvoicePaid,
                now: t0(),
                stored: None,
            }
        ),
        Err(MapError::FirstInvoiceUnpaid)
    );
    let purchases = purchases_for_token(
        TokenKind::Subscription,
        Some(&sub),
        None,
        TokenContext {
            catalog: &catalog,
            register_on: RegisterOn::InvoiceCreated,
            now: t0(),
            stored: None,
        },
    )
    .expect("counts what is due");
    match &purchases.purchases[0] {
        VerifiedPurchase::Subscription(purchase) => {
            assert_eq!(purchase.store, Store::Stripe);
            assert!((purchase.price.as_ref().expect("a price").amount - 9.99).abs() < f64::EPSILON);
        }
        other => panic!("expected a subscription, got {other:?}"),
    }
}
