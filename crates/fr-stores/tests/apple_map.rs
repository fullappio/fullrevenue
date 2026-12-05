//! Ported from the mapping cases of `apps/server/test/apple.test.ts`: signed StoreKit 2
//! transactions go through Apple's signature check and become the verified purchase the pipeline
//! stores. No network and no database: the fixtures are signed with a throwaway PKI.

mod support;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::{DateTime, Utc};
use fr_core::{
    EventType, OfferType, OwnershipType, PeriodType, PriceIncreaseStatus, Store,
    SubscriptionCancelReason,
};
use fr_stores::apple::{
    AppleJwsOptions, AppleRenewalInfo, AppleTransaction, MapOptions, MapOverrides,
    PreviousDetection, Reported, VerifiedPurchase, from_transaction, latest_per_chain,
    verify_apple_jws,
};
use serde_json::{Value, json};
use support::apple::{BUNDLE, DAY, T0, make_pki, sign_jws, transaction};

fn now() -> DateTime<Utc> {
    DateTime::from_timestamp_millis(T0).expect("a valid date")
}

fn verify(pki: &support::apple::Pki, payload: &Value) -> AppleTransaction {
    let options = AppleJwsOptions::new(now()).with_apple_roots(vec![pki.root_der.clone()]);
    verify_apple_jws::<AppleTransaction>(&sign_jws(payload, pki), &options)
        .expect("a signed transaction")
        .normalized()
        .expect("a normalized transaction")
}

fn map(transaction: &AppleTransaction) -> VerifiedPurchase {
    from_transaction(
        transaction,
        &MapOptions {
            store: Store::AppStore,
            renewal: None,
            detected_at: now(),
            previous: None,
            overrides: MapOverrides::default(),
        },
    )
    .expect("maps")
}

fn subscription(purchase: &VerifiedPurchase) -> &fr_stores::apple::VerifiedSubscription {
    purchase.as_subscription().expect("a subscription")
}

#[test]
fn a_signed_production_subscription_maps_to_the_verified_shape() {
    let pki = make_pki();
    let tx = verify(&pki, &transaction(json!({})));
    assert_eq!(tx.bundle_id.as_deref(), Some(BUNDLE));
    assert_eq!(tx.transaction_id(), "2000000001");
    assert_eq!(tx.original_transaction_id(), "2000000001");

    let purchase = map(&tx);
    let subscription = subscription(&purchase);
    assert_eq!(subscription.store, Store::AppStore);
    assert_eq!(subscription.store_key, "2000000001");
    assert_eq!(subscription.product_identifier, "pro_monthly");
    assert!(!subscription.is_sandbox);
    assert_eq!(subscription.period_type, PeriodType::Normal);
    assert_eq!(subscription.ownership_type, OwnershipType::Purchased);
    assert_eq!(subscription.store_transaction_id, "2000000001");
    assert_eq!(subscription.original_transaction_id, "2000000001");
    assert_eq!(subscription.purchase_date.timestamp_millis(), T0);
    assert_eq!(subscription.original_purchase_date.timestamp_millis(), T0);
    assert_eq!(
        subscription
            .expires_date
            .map(|date| date.timestamp_millis()),
        Some(T0 + 30 * DAY)
    );
    assert_eq!(subscription.unsubscribe_detected_at, None);
    assert_eq!(subscription.billing_issues_detected_at, None);
    assert_eq!(subscription.refunded_at, None);
    assert_eq!(
        subscription.price.as_ref().map(|price| price.amount),
        Some(9.99)
    );
    assert_eq!(
        subscription
            .price
            .as_ref()
            .map(|price| price.currency.as_str()),
        Some("USD")
    );
    assert_eq!(subscription.country_code.as_deref(), Some("US"));
    assert_eq!(subscription.offer_type, None);
    assert_eq!(subscription.offer_id, None);
    assert_eq!(purchase.kind().as_str(), "subscription");
}

#[test]
fn a_free_trial_and_a_paid_introductory_offer_map_to_trial_and_intro() {
    let pki = make_pki();
    let trial = verify(
        &pki,
        &transaction(json!({
            "offerType": 1,
            "offerDiscountType": "FREE_TRIAL",
            "offerIdentifier": "intro_week",
            "price": 0,
            "expiresDate": T0 + 7 * DAY,
        })),
    );
    let trial = map(&trial);
    let trial = subscription(&trial);
    assert_eq!(trial.period_type, PeriodType::Trial);
    assert_eq!(trial.offer_type, Some(OfferType::FreeTrial));
    assert_eq!(trial.offer_id.as_deref(), Some("intro_week"));
    assert_eq!(trial.price.as_ref().map(|price| price.amount), Some(0.0));

    let intro = verify(
        &pki,
        &transaction(json!({
            "transactionId": "2000000002",
            "offerType": 1,
            "offerDiscountType": "PAY_AS_YOU_GO",
            "price": 990,
        })),
    );
    let intro = map(&intro);
    let intro = subscription(&intro);
    assert_eq!(intro.period_type, PeriodType::Intro);
    assert_eq!(intro.offer_type, Some(OfferType::Introductory));
    assert_eq!(intro.offer_id, None);
    assert_eq!(intro.price.as_ref().map(|price| price.amount), Some(0.99));

    let code = verify(
        &pki,
        &transaction(json!({
            "transactionId": "2000000003",
            "offerType": 3,
            "offerDiscountType": "PAY_AS_YOU_GO",
            "offerIdentifier": "SPRING",
            "price": 490,
        })),
    );
    let code = map(&code);
    let code = subscription(&code);
    assert_eq!(code.period_type, PeriodType::Intro);
    assert_eq!(code.offer_type, Some(OfferType::OfferCode));
    assert_eq!(code.offer_id.as_deref(), Some("SPRING"));

    let promo = verify(
        &pki,
        &transaction(json!({
            "transactionId": "2000000004",
            "offerType": 2,
            "offerDiscountType": "PAY_AS_YOU_GO",
            "offerIdentifier": "WINBACK50",
            "price": 490,
        })),
    );
    let promo = map(&promo);
    let promo = subscription(&promo);
    assert_eq!(promo.period_type, PeriodType::Normal);
    assert_eq!(promo.offer_type, Some(OfferType::Promotional));
    assert_eq!(promo.offer_id.as_deref(), Some("WINBACK50"));
}

#[test]
fn a_consumable_and_a_non_consumable_land_in_non_subscriptions() {
    let pki = make_pki();
    let coins = verify(
        &pki,
        &transaction(json!({
            "transactionId": "3000000001",
            "productId": "coins_100",
            "type": "Consumable",
            "expiresDate": null,
            "price": 19990,
        })),
    );
    match map(&coins) {
        VerifiedPurchase::NonSubscription(purchase) => {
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
        VerifiedPurchase::Subscription(_) => panic!("a consumable is not a subscription"),
    }

    let lifetime = verify(
        &pki,
        &transaction(json!({
            "transactionId": "3000000002",
            "productId": "lifetime",
            "type": "Non-Consumable",
            "expiresDate": null,
        })),
    );
    match map(&lifetime) {
        VerifiedPurchase::NonSubscription(purchase) => {
            assert!(!purchase.is_consumable);
            assert_eq!(purchase.kind().as_str(), "non_subscription");
        }
        VerifiedPurchase::Subscription(_) => panic!("a non-consumable is not a subscription"),
    }
}

#[test]
fn family_sharing_and_sandbox_are_reported() {
    let pki = make_pki();
    let shared = verify(
        &pki,
        &transaction(json!({ "inAppOwnershipType": "FAMILY_SHARED" })),
    );
    let shared = map(&shared);
    assert_eq!(
        subscription(&shared).ownership_type,
        OwnershipType::FamilyShared
    );

    let sandbox = verify(&pki, &transaction(json!({ "environment": "Sandbox" })));
    assert!(subscription(&map(&sandbox)).is_sandbox);

    // Xcode StoreKit testing payloads are signed by the app's own certificate, not by Apple.
    let pki = make_pki();
    let xcode = transaction(json!({ "environment": "Xcode", "transactionId": "0" }));
    let options = AppleJwsOptions::new(now()).with_xcode_roots(vec![pki.root_der.clone()]);
    // The chain is Apple-shaped here, so the production roots do not accept the Xcode marker: the
    // app's certificate is the only trusted root.
    let tx = verify_apple_jws::<AppleTransaction>(&sign_jws(&xcode, &pki), &options)
        .expect("an Xcode transaction")
        .normalized()
        .expect("normalized");
    assert!(subscription(&map(&tx)).is_sandbox);
}

#[test]
fn a_revoked_transaction_is_a_refund() {
    let pki = make_pki();
    let refund_at = T0 + 5 * DAY;
    let tx = verify(
        &pki,
        &transaction(json!({
            "revocationDate": refund_at,
            "revocationReason": 0,
            "signedDate": refund_at,
        })),
    );
    let purchase = map(&tx);
    let subscription = subscription(&purchase);
    assert_eq!(
        subscription.refunded_at.map(|date| date.timestamp_millis()),
        Some(refund_at)
    );
    assert_eq!(subscription.revocation_reason, Some(0));

    // The lifecycle event is a CANCELLATION with CUSTOMER_SUPPORT, as RevenueCat reports a refund.
    let events = fr_core::diff_subscription(
        None,
        &subscription.to_subscription(),
        DateTime::from_timestamp_millis(refund_at).unwrap(),
    );
    let cancellation = events
        .iter()
        .find(|event| event.event_type == EventType::Cancellation)
        .expect("a cancellation");
    assert_eq!(
        cancellation
            .cancel_reason
            .as_ref()
            .map(|reason| reason.as_str()),
        Some("CUSTOMER_SUPPORT")
    );
    assert_eq!(cancellation.is_refund, Some(true));
}

#[test]
fn a_billing_retry_keeps_the_payment_failure_from_the_period_end() {
    let pki = make_pki();
    let grace_end = T0 + 46 * DAY;
    let tx = verify(&pki, &transaction(json!({})));
    let renewal = serde_json::from_value::<AppleRenewalInfo>(json!({
        "originalTransactionId": "2000000001",
        "isInBillingRetryPeriod": true,
        "gracePeriodExpiresDate": grace_end,
        "expirationIntent": 2,
    }))
    .expect("renewal info");
    let detected_at = DateTime::from_timestamp_millis(T0 + 31 * DAY).unwrap();
    let first = subscription(&map(&tx)).clone();
    let purchase = from_transaction(
        &tx,
        &MapOptions {
            store: Store::AppStore,
            renewal: Some(&renewal),
            detected_at,
            previous: None,
            overrides: MapOverrides::default(),
        },
    )
    .expect("maps");
    let subscription = subscription(&purchase);
    assert_eq!(
        subscription
            .billing_issues_detected_at
            .map(|date| date.timestamp_millis()),
        Some(T0 + 30 * DAY)
    );
    assert_eq!(
        subscription
            .unsubscribe_detected_at
            .map(|date| date.timestamp_millis()),
        Some(T0 + 30 * DAY)
    );
    assert_eq!(
        subscription
            .grace_period_expires_date
            .map(|date| date.timestamp_millis()),
        Some(grace_end)
    );

    let events = fr_core::diff_subscription(
        Some(&first.to_subscription()),
        &subscription.to_subscription(),
        detected_at,
    );
    assert_eq!(
        events
            .iter()
            .map(|event| event.event_type)
            .collect::<Vec<_>>(),
        [EventType::BillingIssue, EventType::Cancellation]
    );
    assert_eq!(
        events[1]
            .cancel_reason
            .as_ref()
            .map(|reason| reason.as_str()),
        Some("BILLING_ERROR")
    );
}

#[test]
fn a_stored_billing_issue_does_not_move() {
    let pki = make_pki();
    let tx = verify(&pki, &transaction(json!({})));
    let renewal = serde_json::from_value::<AppleRenewalInfo>(json!({
        "originalTransactionId": "2000000001",
        "isInBillingRetryPeriod": true,
    }))
    .expect("renewal info");
    let first_issue = DateTime::from_timestamp_millis(T0 + 30 * DAY).unwrap();
    let purchase = from_transaction(
        &tx,
        &MapOptions {
            store: Store::AppStore,
            renewal: Some(&renewal),
            detected_at: DateTime::from_timestamp_millis(T0 + 40 * DAY).unwrap(),
            previous: Some(PreviousDetection {
                unsubscribe_detected_at: None,
                billing_issues_detected_at: Some(first_issue),
            }),
            overrides: MapOverrides::default(),
        },
    )
    .expect("maps");
    assert_eq!(
        subscription(&purchase).billing_issues_detected_at,
        Some(first_issue)
    );
}

#[test]
fn price_increase_consent_and_win_back_offers_come_from_the_renewal_info() {
    let pki = make_pki();
    let tx = verify(&pki, &transaction(json!({})));
    let renewal = serde_json::from_value::<AppleRenewalInfo>(json!({
        "originalTransactionId": "2000000001",
        "priceIncreaseStatus": 0,
        "expirationIntent": 3,
        "eligibleWinBackOfferIds": ["winback_1", "winback_2"],
    }))
    .expect("renewal info");
    let purchase = from_transaction(
        &tx,
        &MapOptions {
            store: Store::AppStore,
            renewal: Some(&renewal),
            detected_at: now(),
            previous: None,
            overrides: MapOverrides::default(),
        },
    )
    .expect("maps");
    let subscription = subscription(&purchase);
    assert_eq!(
        subscription.price_increase_status,
        Reported::Present(PriceIncreaseStatus::Pending)
    );
    assert_eq!(
        subscription.cancel_reason,
        Reported::Present(SubscriptionCancelReason::PriceIncrease)
    );
    assert_eq!(
        subscription.eligible_win_back_offer_ids,
        Reported::Present(vec!["winback_1".into(), "winback_2".into()])
    );
}

#[test]
fn the_latest_transaction_of_each_chain_is_the_one_applied() {
    let pki = make_pki();
    let first = verify(&pki, &transaction(json!({})));
    let renewed = verify(
        &pki,
        &transaction(json!({
            "transactionId": "2000000011",
            "originalTransactionId": "2000000001",
            "purchaseDate": T0 + 30 * DAY,
            "expiresDate": T0 + 60 * DAY,
        })),
    );
    let lifetime = verify(
        &pki,
        &transaction(json!({
            "transactionId": "3000000009",
            "productId": "lifetime",
            "type": "Non-Consumable",
            "expiresDate": null,
        })),
    );
    let latest = latest_per_chain(&[first, renewed, lifetime]);
    let ids: Vec<&str> = latest
        .iter()
        .map(AppleTransaction::transaction_id)
        .collect();
    assert_eq!(ids, ["2000000011", "3000000009"]);
    assert_eq!(
        subscription(&map(&latest[0]))
            .expires_date
            .map(|date| date.timestamp_millis()),
        Some(T0 + 60 * DAY)
    );
}

#[test]
fn a_tampered_payload_does_not_verify() {
    let pki = make_pki();
    let signed = sign_jws(&transaction(json!({})), &pki);
    let parts: Vec<&str> = signed.split('.').collect();
    let forged = URL_SAFE_NO_PAD.encode(
        serde_json::to_vec(&transaction(json!({ "expiresDate": T0 + 3650 * DAY }))).unwrap(),
    );
    let tampered = format!("{}.{}.{}", parts[0], forged, parts[2]);
    let options = AppleJwsOptions::new(now()).with_apple_roots(vec![pki.root_der.clone()]);
    let error = verify_apple_jws::<AppleTransaction>(&tampered, &options).expect_err("tampered");
    assert_eq!(
        error.to_string(),
        "Invalid JWS: signature verification failed"
    );
}

#[test]
fn a_transaction_without_its_required_fields_is_not_a_transaction() {
    let pki = make_pki();
    let options = AppleJwsOptions::new(now()).with_apple_roots(vec![pki.root_der.clone()]);
    let payload = json!({
        "bundleId": BUNDLE,
        "productId": "pro_monthly",
        "type": "Auto-Renewable Subscription",
    });
    let tx = verify_apple_jws::<AppleTransaction>(&sign_jws(&payload, &pki), &options)
        .expect("verifies");
    assert_eq!(
        tx.normalized(),
        Err(fr_stores::apple::MapError::NotATransaction)
    );
}
