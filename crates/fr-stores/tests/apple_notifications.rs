//! Ported from `apps/server/test/apple-notifications.test.ts`: App Store Server Notifications V2 go
//! through Apple's signature check, become the state change the handler applies, and produce the
//! lifecycle events `fr-core` derives. No network and no database.

mod support;

use chrono::{DateTime, Utc};
use fr_core::{DerivedEvent, EventType, NonSubscription};
use fr_stores::apple::{
    AppleJwsOptions, AppleTransaction, ApplyDecision, NotificationAction, NotificationError,
    NotificationPayload, StoredChain, action_of, check_app, overrides, plan_application, refund_at,
    verify_apple_jws, verify_notification_body,
};
use serde_json::json;
use support::apple::{
    BUNDLE, DAY, Pki, T0, make_pki, notification_body, renewal, sign_jws, transaction,
};

const APP_APPLE_ID: i64 = 1_234_567_890;

fn now(millis: i64) -> DateTime<Utc> {
    DateTime::from_timestamp_millis(millis).expect("a valid date")
}

fn options(pki: &Pki) -> AppleJwsOptions {
    AppleJwsOptions::new(now(T0)).with_apple_roots(vec![pki.root_der.clone()])
}

fn verified(pki: &Pki, body: &str) -> NotificationPayload {
    verify_notification_body(body, &options(pki)).expect("a signed notification")
}

fn verified_transaction(pki: &Pki, signed: &str) -> AppleTransaction {
    verify_apple_jws::<AppleTransaction>(signed, &options(pki))
        .expect("a signed transaction")
        .normalized()
        .expect("a normalized transaction")
}

/// What one notification did, like the server's `processNotification` plus `applyFromStore`.
struct Processed {
    action: NotificationAction,
    subscription: Option<fr_stores::apple::VerifiedSubscription>,
    events: Vec<DerivedEvent>,
}

/// Applies a notification to the stored subscription and returns the derived events.
fn process(
    pki: &Pki,
    body: &str,
    stored: Option<&fr_stores::apple::VerifiedSubscription>,
    at_ms: i64,
    create_if_unknown: bool,
) -> Processed {
    let mut notification = verified(pki, body);
    // The TypeScript harness signs every notification at the test's clock (`send()` overrides
    // `signedDate`), so the detection times follow the moment simulated here.
    notification.signed_date = Some(at_ms);
    check_app(&notification, Some(BUNDLE), Some(APP_APPLE_ID)).expect("this app");
    let action = action_of(&notification);
    if !matches!(action, NotificationAction::StateChange) {
        return Processed {
            action,
            subscription: stored.cloned(),
            events: Vec::new(),
        };
    }
    let signed = notification
        .signed_transaction_info()
        .expect("a signed transaction");
    let transaction = verified_transaction(pki, signed);
    let renewal = notification
        .signed_renewal_info()
        .map(|signed| verify_apple_jws(signed, &options(pki)).expect("signed renewal info"));
    let decision = plan_application(
        &notification,
        &transaction,
        renewal.as_ref(),
        fr_core::Store::AppStore,
        now(at_ms),
        stored.map(StoredChain::from_subscription).as_ref(),
        create_if_unknown,
    )
    .expect("a plan");
    let ApplyDecision::Apply(plan) = decision else {
        return Processed {
            action,
            subscription: stored.cloned(),
            events: Vec::new(),
        };
    };
    let next = plan
        .purchase
        .as_subscription()
        .expect("a subscription")
        .clone();
    let events = fr_core::diff_subscription(
        stored
            .map(fr_stores::apple::VerifiedSubscription::to_subscription)
            .as_ref(),
        &next.to_subscription(),
        now(at_ms),
    );
    Processed {
        action,
        subscription: Some(next),
        events,
    }
}

fn event_types(events: &[DerivedEvent]) -> Vec<EventType> {
    events.iter().map(|event| event.event_type).collect()
}

fn initial(pki: &Pki) -> fr_stores::apple::VerifiedSubscription {
    let body = notification_body(
        pki,
        "SUBSCRIBED",
        Some("INITIAL_BUY"),
        Some(&transaction(json!({}))),
        None,
        json!({}),
    );
    process(pki, &body, None, T0, false)
        .subscription
        .expect("the purchase")
}

#[test]
fn a_notification_stores_the_raw_body_verifies_it_and_answers() {
    let pki = make_pki();
    let renewed = transaction(json!({
        "transactionId": "2000000002",
        "originalTransactionId": "2000000001",
        "purchaseDate": T0 + 30 * DAY,
        "expiresDate": T0 + 60 * DAY,
        "signedDate": T0 + 30 * DAY,
    }));
    let body = notification_body(
        &pki,
        "DID_RENEW",
        None,
        Some(&renewed),
        Some(&renewal(json!({}))),
        json!({}),
    );
    let notification = verified(&pki, &body);
    assert_eq!(notification.notification_type(), Some("DID_RENEW"));
    assert_eq!(notification.subtype(), None);
    assert_eq!(notification.environment().as_deref(), Some("production"));
    assert_eq!(notification.bundle_id(), Some(BUNDLE));
    assert_eq!(
        notification.notification_uuid.as_deref(),
        Some("6c4f6a9e-0000-4000-8000-000000000000")
    );
    assert_eq!(notification.signed_date, Some(T0 + 30 * DAY + 1000));
    assert!(notification.signed_transaction_info().is_some());
    assert!(notification.signed_renewal_info().is_some());
    assert_eq!(action_of(&notification), NotificationAction::StateChange);
    check_app(&notification, Some(BUNDLE), Some(APP_APPLE_ID)).expect("this app");
}

#[test]
fn an_unverifiable_payload_is_rejected() {
    let pki = make_pki();
    let other = make_pki();
    let body = notification_body(
        &other,
        "DID_RENEW",
        None,
        Some(&transaction(json!({}))),
        None,
        json!({}),
    );
    let error = verify_notification_body(&body, &options(&pki)).expect_err("untrusted");
    assert_eq!(
        error.to_string(),
        "The signed payload is not valid: The certificate chain does not lead to a trusted root."
    );
    assert!(matches!(
        error,
        fr_stores::apple::NotificationVerifyError::Jws(_)
    ));
}

#[test]
fn bad_json_and_a_missing_signed_payload_are_rejected() {
    let pki = make_pki();
    assert_eq!(
        verify_notification_body("{nope", &options(&pki))
            .expect_err("not JSON")
            .to_string(),
        "The body is not JSON."
    );
    assert_eq!(
        verify_notification_body("{}", &options(&pki))
            .expect_err("no payload")
            .to_string(),
        "signedPayload is missing."
    );
    assert_eq!(
        fr_stores::apple::decode_signed_payload("[]"),
        Err(NotificationError::MissingSignedPayload)
    );
}

#[test]
fn a_notification_for_another_bundle_or_apple_app_is_rejected() {
    let wrong_bundle: NotificationPayload = serde_json::from_value(json!({
        "notificationType": "DID_RENEW",
        "data": { "bundleId": "com.evil.app", "environment": "Production" },
    }))
    .expect("a notification");
    assert_eq!(
        check_app(&wrong_bundle, Some(BUNDLE), None),
        Err(NotificationError::WrongBundle {
            found: "com.evil.app".into(),
            expected: BUNDLE.into(),
        })
    );

    let wrong_app: NotificationPayload = serde_json::from_value(json!({
        "notificationType": "TEST",
        "data": { "bundleId": BUNDLE, "environment": "Production", "appAppleId": 99 },
    }))
    .expect("a notification");
    assert_eq!(
        check_app(&wrong_app, Some(BUNDLE), Some(APP_APPLE_ID)),
        Err(NotificationError::WrongAppAppleId {
            found: 99,
            expected: APP_APPLE_ID,
        })
    );
    // A sandbox notification is not checked against the production Apple app id.
    let sandbox: NotificationPayload = serde_json::from_value(json!({
        "notificationType": "TEST",
        "data": { "bundleId": BUNDLE, "environment": "Sandbox", "appAppleId": 99 },
    }))
    .expect("a notification");
    check_app(&sandbox, Some(BUNDLE), Some(APP_APPLE_ID)).expect("sandbox");
}

#[test]
fn subscribed_initial_buy_records_initial_purchase() {
    let pki = make_pki();
    let processed = process(
        &pki,
        &notification_body(
            &pki,
            "SUBSCRIBED",
            Some("INITIAL_BUY"),
            Some(&transaction(json!({}))),
            None,
            json!({}),
        ),
        None,
        T0,
        false,
    );
    assert_eq!(processed.action, NotificationAction::StateChange);
    assert_eq!(event_types(&processed.events), [EventType::InitialPurchase]);
    let subscription = processed.subscription.expect("the purchase");
    assert_eq!(subscription.store_transaction_id, "2000000001");
    assert!(!subscription.is_sandbox);
}

#[test]
fn posting_the_same_transaction_again_changes_nothing_and_records_no_event() {
    let pki = make_pki();
    let stored = initial(&pki);
    let again = process(
        &pki,
        &notification_body(
            &pki,
            "SUBSCRIBED",
            Some("INITIAL_BUY"),
            Some(&transaction(json!({}))),
            None,
            json!({}),
        ),
        Some(&stored),
        T0,
        false,
    );
    assert!(again.events.is_empty());
}

#[test]
fn a_free_trial_subscription_is_a_trial_initial_purchase() {
    let pki = make_pki();
    let processed = process(
        &pki,
        &notification_body(
            &pki,
            "SUBSCRIBED",
            Some("INITIAL_BUY"),
            Some(&transaction(json!({
                "offerType": 1,
                "offerDiscountType": "FREE_TRIAL",
                "price": 0,
                "expiresDate": T0 + 7 * DAY,
            }))),
            None,
            json!({}),
        ),
        None,
        T0,
        true,
    );
    assert_eq!(event_types(&processed.events), [EventType::InitialPurchase]);
    let subscription = processed.subscription.expect("the purchase");
    assert_eq!(subscription.period_type, fr_core::PeriodType::Trial);
    assert_eq!(subscription.offer_type, Some(fr_core::OfferType::FreeTrial));
}

#[test]
fn an_app_account_token_names_the_customer() {
    let pki = make_pki();
    let notification = verified(
        &pki,
        &notification_body(
            &pki,
            "SUBSCRIBED",
            Some("INITIAL_BUY"),
            Some(&transaction(json!({
                "appAccountToken": "3f1c2a52-6f4e-4a8e-9f0e-0b8a5b1a7c11",
            }))),
            None,
            json!({}),
        ),
    );
    let transaction = verified_transaction(
        &pki,
        notification
            .signed_transaction_info()
            .expect("a transaction"),
    );
    let decision = plan_application(
        &notification,
        &transaction,
        None,
        fr_core::Store::AppStore,
        now(T0),
        None,
        true,
    )
    .expect("a plan");
    let ApplyDecision::Apply(plan) = decision else {
        panic!("a state change");
    };
    assert!(plan.create_if_unknown);
    assert_eq!(
        plan.app_user_id_hint.as_deref(),
        Some("3f1c2a52-6f4e-4a8e-9f0e-0b8a5b1a7c11")
    );
}

#[test]
fn did_renew_records_renewal_and_moves_the_period() {
    let pki = make_pki();
    let stored = initial(&pki);
    let renewed = transaction(json!({
        "transactionId": "2000000002",
        "originalTransactionId": "2000000001",
        "purchaseDate": T0 + 30 * DAY,
        "expiresDate": T0 + 60 * DAY,
        "signedDate": T0 + 30 * DAY,
    }));
    let processed = process(
        &pki,
        &notification_body(
            &pki,
            "DID_RENEW",
            None,
            Some(&renewed),
            Some(&renewal(json!({}))),
            json!({}),
        ),
        Some(&stored),
        T0 + 30 * DAY,
        false,
    );
    assert_eq!(event_types(&processed.events), [EventType::Renewal]);
    let subscription = processed.subscription.expect("the purchase");
    assert_eq!(subscription.store_transaction_id, "2000000002");
    assert_eq!(
        subscription
            .expires_date
            .map(|date| date.timestamp_millis()),
        Some(T0 + 60 * DAY)
    );
}

#[test]
fn subscribed_resubscribe_shortly_after_expiry_records_renewal() {
    let pki = make_pki();
    let stored = initial(&pki);
    let back = transaction(json!({
        "transactionId": "2000000003",
        "originalTransactionId": "2000000001",
        "purchaseDate": T0 + 30 * DAY + 3_600_000,
        "expiresDate": T0 + 60 * DAY,
        "signedDate": T0 + 30 * DAY + 3_600_000,
    }));
    let processed = process(
        &pki,
        &notification_body(
            &pki,
            "SUBSCRIBED",
            Some("RESUBSCRIBE"),
            Some(&back),
            Some(&renewal(json!({}))),
            json!({}),
        ),
        Some(&stored),
        T0 + 30 * DAY + 3_600_000,
        false,
    );
    assert_eq!(event_types(&processed.events), [EventType::Renewal]);
}

#[test]
fn did_fail_to_renew_grace_period_records_a_billing_issue_and_a_cancellation() {
    let pki = make_pki();
    let stored = initial(&pki);
    let grace_end = T0 + 46 * DAY;
    let processed = process(
        &pki,
        &notification_body(
            &pki,
            "DID_FAIL_TO_RENEW",
            Some("GRACE_PERIOD"),
            Some(&transaction(json!({}))),
            Some(&renewal(json!({
                "isInBillingRetryPeriod": true,
                "gracePeriodExpiresDate": grace_end,
                "expirationIntent": 2,
            }))),
            json!({}),
        ),
        Some(&stored),
        T0 + 30 * DAY + 60_000,
        false,
    );
    assert_eq!(
        event_types(&processed.events),
        [EventType::BillingIssue, EventType::Cancellation]
    );
    assert_eq!(
        processed.events[1]
            .cancel_reason
            .as_ref()
            .map(|reason| reason.as_str()),
        Some("BILLING_ERROR")
    );
    let subscription = processed.subscription.expect("the purchase");
    assert_eq!(
        subscription
            .billing_issues_detected_at
            .map(|date| date.timestamp_millis()),
        Some(T0 + 30 * DAY)
    );
    assert_eq!(
        subscription
            .grace_period_expires_date
            .map(|date| date.timestamp_millis()),
        Some(grace_end)
    );
}

#[test]
fn grace_period_expired_sends_no_second_billing_issue() {
    let pki = make_pki();
    let stored = initial(&pki);
    let grace_end = T0 + 46 * DAY;
    let retry = renewal(json!({
        "isInBillingRetryPeriod": true,
        "gracePeriodExpiresDate": grace_end,
        "expirationIntent": 2,
    }));
    let failed = process(
        &pki,
        &notification_body(
            &pki,
            "DID_FAIL_TO_RENEW",
            Some("GRACE_PERIOD"),
            Some(&transaction(json!({}))),
            Some(&retry),
            json!({}),
        ),
        Some(&stored),
        T0 + 30 * DAY + 60_000,
        false,
    );
    let after_failure = failed.subscription.expect("the purchase");
    let expired = process(
        &pki,
        &notification_body(
            &pki,
            "GRACE_PERIOD_EXPIRED",
            None,
            Some(&transaction(json!({}))),
            Some(&retry),
            json!({}),
        ),
        Some(&after_failure),
        grace_end + 60_000,
        false,
    );
    assert!(expired.events.is_empty());
    let subscription = expired.subscription.expect("the purchase");
    assert_eq!(
        subscription
            .billing_issues_detected_at
            .map(|date| date.timestamp_millis()),
        Some(T0 + 30 * DAY)
    );
}

#[test]
fn auto_renew_disabled_is_a_cancellation_and_enabled_an_uncancellation() {
    let pki = make_pki();
    let stored = initial(&pki);
    let off = process(
        &pki,
        &notification_body(
            &pki,
            "DID_CHANGE_RENEWAL_STATUS",
            Some("AUTO_RENEW_DISABLED"),
            Some(&transaction(json!({ "signedDate": T0 + 10 * DAY }))),
            Some(&renewal(json!({ "autoRenewStatus": 0 }))),
            json!({}),
        ),
        Some(&stored),
        T0 + 10 * DAY,
        false,
    );
    assert_eq!(event_types(&off.events), [EventType::Cancellation]);
    let cancelled = off.subscription.expect("the purchase");
    assert_eq!(
        cancelled
            .unsubscribe_detected_at
            .map(|date| date.timestamp_millis()),
        Some(T0 + 10 * DAY)
    );

    // Apple retries the same notification: nothing new.
    let again = process(
        &pki,
        &notification_body(
            &pki,
            "DID_CHANGE_RENEWAL_STATUS",
            Some("AUTO_RENEW_DISABLED"),
            Some(&transaction(json!({ "signedDate": T0 + 10 * DAY }))),
            Some(&renewal(json!({ "autoRenewStatus": 0 }))),
            json!({}),
        ),
        Some(&cancelled),
        T0 + 10 * DAY + 1000,
        false,
    );
    assert!(again.events.is_empty());

    let on = process(
        &pki,
        &notification_body(
            &pki,
            "DID_CHANGE_RENEWAL_STATUS",
            Some("AUTO_RENEW_ENABLED"),
            Some(&transaction(json!({ "signedDate": T0 + 11 * DAY }))),
            Some(&renewal(json!({ "autoRenewStatus": 1 }))),
            json!({}),
        ),
        Some(&cancelled),
        T0 + 11 * DAY,
        false,
    );
    assert_eq!(event_types(&on.events), [EventType::Uncancellation]);
    assert_eq!(
        on.subscription
            .expect("the purchase")
            .unsubscribe_detected_at,
        None
    );
}

#[test]
fn expired_voluntary_is_a_cancellation() {
    let pki = make_pki();
    let stored = initial(&pki);
    let processed = process(
        &pki,
        &notification_body(
            &pki,
            "EXPIRED",
            Some("VOLUNTARY"),
            Some(&transaction(
                json!({ "signedDate": T0 + 30 * DAY + 60_000 }),
            )),
            Some(&renewal(
                json!({ "autoRenewStatus": 0, "expirationIntent": 1 }),
            )),
            json!({}),
        ),
        Some(&stored),
        T0 + 30 * DAY + 60_000,
        false,
    );
    assert_eq!(event_types(&processed.events), [EventType::Cancellation]);
    assert_eq!(
        processed.events[0]
            .cancel_reason
            .as_ref()
            .map(|reason| reason.as_str()),
        Some("UNSUBSCRIBE")
    );
}

#[test]
fn refund_is_a_customer_support_cancellation_and_reversal_restores_access() {
    let pki = make_pki();
    let stored = initial(&pki);
    let refund_at = T0 + 5 * DAY - 60_000;
    let refund = process(
        &pki,
        &notification_body(
            &pki,
            "REFUND",
            None,
            Some(&transaction(json!({
                "revocationDate": refund_at,
                "revocationReason": 0,
                "signedDate": T0 + 5 * DAY,
            }))),
            None,
            json!({}),
        ),
        Some(&stored),
        T0 + 5 * DAY,
        false,
    );
    assert_eq!(event_types(&refund.events), [EventType::Cancellation]);
    assert_eq!(
        refund.events[0]
            .cancel_reason
            .as_ref()
            .map(|reason| reason.as_str()),
        Some("CUSTOMER_SUPPORT")
    );
    assert_eq!(refund.events[0].is_refund, Some(true));
    let refunded = refund.subscription.expect("the purchase");
    assert_eq!(
        refunded.refunded_at.map(|date| date.timestamp_millis()),
        Some(refund_at)
    );
    // The stored period keeps its end; entitlement lookups clip it to the refund time.
    assert_eq!(
        refunded
            .to_subscription()
            .expires_date
            .map(|date| date.timestamp_millis()),
        Some(T0 + 30 * DAY)
    );

    let reversed = process(
        &pki,
        &notification_body(
            &pki,
            "REFUND_REVERSED",
            None,
            Some(&transaction(json!({ "signedDate": T0 + 6 * DAY }))),
            None,
            json!({}),
        ),
        Some(&refunded),
        T0 + 6 * DAY,
        false,
    );
    assert_eq!(event_types(&reversed.events), [EventType::RefundReversed]);
    assert_eq!(
        reversed
            .subscription
            .expect("the purchase")
            .to_subscription()
            .expires_date
            .map(|date| date.timestamp_millis()),
        Some(T0 + 30 * DAY)
    );
}

#[test]
fn a_refund_of_an_earlier_period_does_not_touch_the_current_one() {
    let pki = make_pki();
    let first = initial(&pki);
    let renewed = transaction(json!({
        "transactionId": "2000000002",
        "originalTransactionId": "2000000001",
        "purchaseDate": T0 + 30 * DAY,
        "expiresDate": T0 + 60 * DAY,
        "signedDate": T0 + 30 * DAY,
    }));
    let stored = process(
        &pki,
        &notification_body(
            &pki,
            "DID_RENEW",
            None,
            Some(&renewed),
            Some(&renewal(json!({}))),
            json!({}),
        ),
        Some(&first),
        T0 + 30 * DAY,
        false,
    )
    .subscription
    .expect("the purchase");
    assert_eq!(stored.store_transaction_id, "2000000002");
    let notification = verified(
        &pki,
        &notification_body(
            &pki,
            "REFUND",
            None,
            Some(&transaction(json!({
                "purchaseDate": T0 - 30 * DAY,
                "expiresDate": T0,
                "revocationDate": T0 + 35 * DAY,
                "signedDate": T0 + 35 * DAY,
            }))),
            None,
            json!({}),
        ),
    );
    let transaction = verified_transaction(
        &pki,
        notification
            .signed_transaction_info()
            .expect("a transaction"),
    );
    let decision = plan_application(
        &notification,
        &transaction,
        None,
        fr_core::Store::AppStore,
        now(T0 + 35 * DAY),
        Some(&StoredChain::from_subscription(&stored)),
        false,
    )
    .expect("a plan");
    assert_eq!(
        decision,
        ApplyDecision::OlderPeriod {
            record_refund: true
        }
    );
    assert_eq!(
        refund_at(&transaction, now(T0 + 35 * DAY))
            .unwrap()
            .timestamp_millis(),
        T0 + 35 * DAY
    );
}

#[test]
fn revoke_removes_a_family_members_access() {
    let pki = make_pki();
    let shared = transaction(json!({
        "inAppOwnershipType": "FAMILY_SHARED",
        "signedDate": T0 + 3 * DAY,
    }));
    let stored = process(
        &pki,
        &notification_body(
            &pki,
            "SUBSCRIBED",
            Some("INITIAL_BUY"),
            Some(&shared),
            None,
            json!({}),
        ),
        None,
        T0,
        false,
    )
    .subscription
    .expect("the purchase");
    assert_eq!(stored.ownership_type, fr_core::OwnershipType::FamilyShared);
    let revoked = process(
        &pki,
        &notification_body(
            &pki,
            "REVOKE",
            None,
            Some(&transaction(json!({
                "inAppOwnershipType": "FAMILY_SHARED",
                "revocationDate": T0 + 3 * DAY,
                "revocationReason": 0,
                "signedDate": T0 + 3 * DAY,
            }))),
            None,
            json!({}),
        ),
        Some(&stored),
        T0 + 3 * DAY,
        false,
    );
    assert_eq!(event_types(&revoked.events), [EventType::Cancellation]);
    assert_eq!(
        revoked
            .subscription
            .expect("the purchase")
            .refunded_at
            .map(|date| date.timestamp_millis()),
        Some(T0 + 3 * DAY)
    );
}

#[test]
fn renewal_extended_is_subscription_extended() {
    let pki = make_pki();
    let stored = initial(&pki);
    let processed = process(
        &pki,
        &notification_body(
            &pki,
            "RENEWAL_EXTENDED",
            None,
            Some(&transaction(
                json!({ "expiresDate": T0 + 37 * DAY, "signedDate": T0 + DAY }),
            )),
            None,
            json!({}),
        ),
        Some(&stored),
        T0 + DAY,
        false,
    );
    assert_eq!(
        event_types(&processed.events),
        [EventType::SubscriptionExtended]
    );
    assert_eq!(
        processed
            .subscription
            .expect("the purchase")
            .expires_date
            .map(|date| date.timestamp_millis()),
        Some(T0 + 37 * DAY)
    );
}

#[test]
fn offer_redeemed_on_an_active_subscription_records_nothing_until_the_discount_renews() {
    let pki = make_pki();
    let stored = initial(&pki);
    let processed = process(
        &pki,
        &notification_body(
            &pki,
            "OFFER_REDEEMED",
            None,
            Some(&transaction(json!({}))),
            None,
            json!({}),
        ),
        Some(&stored),
        T0,
        false,
    );
    assert_eq!(processed.action, NotificationAction::StateChange);
    assert!(processed.events.is_empty());
}

#[test]
fn price_increase_records_each_consent_status_once() {
    let pki = make_pki();
    let stored = initial(&pki);
    let pending = process(
        &pki,
        &notification_body(
            &pki,
            "PRICE_INCREASE",
            Some("PENDING"),
            Some(&transaction(json!({}))),
            None,
            json!({}),
        ),
        Some(&stored),
        T0,
        false,
    );
    assert_eq!(
        event_types(&pending.events),
        [EventType::PriceIncreaseConsentRequired]
    );
    let with_pending = pending.subscription.expect("the purchase");
    let again = process(
        &pki,
        &notification_body(
            &pki,
            "PRICE_INCREASE",
            Some("PENDING"),
            Some(&transaction(json!({}))),
            None,
            json!({}),
        ),
        Some(&with_pending),
        T0 + 1000,
        false,
    );
    assert!(again.events.is_empty());
    let accepted = process(
        &pki,
        &notification_body(
            &pki,
            "PRICE_INCREASE",
            Some("ACCEPTED"),
            Some(&transaction(json!({}))),
            None,
            json!({}),
        ),
        Some(&with_pending),
        T0 + 2000,
        false,
    );
    assert_eq!(
        event_types(&accepted.events),
        [EventType::PriceIncreaseConsentApproved]
    );
}

#[test]
fn consumption_request_is_accepted_and_records_no_event() {
    let pki = make_pki();
    let coins = transaction(json!({
        "transactionId": "3000000001",
        "productId": "coins_100",
        "type": "Consumable",
        "expiresDate": null,
        "signedDate": T0 + DAY,
    }));
    let notification = verified(
        &pki,
        &notification_body(
            &pki,
            "CONSUMPTION_REQUEST",
            None,
            Some(&coins),
            None,
            json!({ "data": {
                "bundleId": BUNDLE,
                "environment": "Production",
                "appAppleId": APP_APPLE_ID,
                "signedTransactionInfo": sign_jws(&coins, &pki),
                "consumptionRequestReason": "UNSATISFIED_WITH_PURCHASE",
            } }),
        ),
    );
    assert_eq!(
        action_of(&notification),
        NotificationAction::ConsumptionRequest {
            reason: Some("UNSATISFIED_WITH_PURCHASE".into()),
            requested_at_ms: Some(T0 + DAY + 1000),
        }
    );
    assert_eq!(
        fr_stores::apple::consumption_version_of(&verified_transaction(
            &pki,
            notification.signed_transaction_info().unwrap()
        )),
        fr_stores::apple::ConsumptionVersion::V2
    );
}

#[test]
fn one_time_charge_records_a_non_renewing_purchase_for_the_named_customer() {
    let pki = make_pki();
    let coins = transaction(json!({
        "transactionId": "3000000002",
        "productId": "coins_100",
        "type": "Consumable",
        "expiresDate": null,
        "appAccountToken": "8d5c6f7e-1111-4222-8333-944455556666",
    }));
    let notification = verified(
        &pki,
        &notification_body(&pki, "ONE_TIME_CHARGE", None, Some(&coins), None, json!({})),
    );
    assert_eq!(action_of(&notification), NotificationAction::StateChange);
    let transaction = verified_transaction(
        &pki,
        notification
            .signed_transaction_info()
            .expect("a transaction"),
    );
    let decision = plan_application(
        &notification,
        &transaction,
        None,
        fr_core::Store::AppStore,
        now(T0),
        None,
        true,
    )
    .expect("a plan");
    let ApplyDecision::Apply(plan) = decision else {
        panic!("a state change");
    };
    assert_eq!(
        plan.app_user_id_hint.as_deref(),
        Some("8d5c6f7e-1111-4222-8333-944455556666")
    );
    let verified_one_time = match &plan.purchase {
        fr_stores::apple::VerifiedPurchase::NonSubscription(purchase) => purchase,
        fr_stores::apple::VerifiedPurchase::Subscription(_) => panic!("a one-time purchase"),
    };
    let non_subscription = NonSubscription {
        id: "tx1".into(),
        product_identifier: verified_one_time.product_identifier.clone(),
        store: verified_one_time.store,
        is_sandbox: verified_one_time.is_sandbox,
        purchase_date: verified_one_time.purchase_date,
        original_purchase_date: None,
        store_transaction_id: verified_one_time.store_transaction_id.clone(),
        price: verified_one_time.price.clone(),
        display_name: None,
        is_consumable: Some(verified_one_time.is_consumable),
        refunded_at: verified_one_time.refunded_at,
    };
    assert_eq!(
        verified_one_time.price.as_ref().map(|price| price.amount),
        Some(9.99)
    );
    assert_eq!(
        verified_one_time
            .price
            .as_ref()
            .map(|price| price.currency.as_str()),
        Some("USD")
    );
    let events = fr_core::diff_non_subscription(None, &non_subscription);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].event_type, EventType::NonRenewingPurchase);
}

#[test]
fn test_notifications_are_acknowledged_and_change_nothing() {
    let pki = make_pki();
    let body = notification_body(&pki, "TEST", None, None, None, json!({}));
    let notification = verified(&pki, &body);
    assert_eq!(action_of(&notification), NotificationAction::Acknowledge);
    assert_eq!(notification.signed_transaction_info(), None);
    assert_eq!(
        overrides("TEST", None),
        fr_stores::apple::MapOverrides::default()
    );
}

#[test]
fn a_summary_notification_is_acknowledged() {
    let pki = make_pki();
    let body = notification_body(
        &pki,
        "RENEWAL_EXTENSION",
        Some("SUMMARY"),
        None,
        None,
        json!({ "summary": { "bundleId": BUNDLE, "environment": "Production" } }),
    );
    let notification = verified(&pki, &body);
    assert_eq!(action_of(&notification), NotificationAction::Acknowledge);
    assert_eq!(notification.environment().as_deref(), Some("production"));
    check_app(&notification, Some(BUNDLE), None).expect("this app");
}

#[test]
fn a_notification_without_a_signed_transaction_observes_the_purchase() {
    let pki = make_pki();
    let body = notification_body(
        &pki,
        "DID_RENEW",
        None,
        None,
        None,
        json!({ "data": { "bundleId": BUNDLE, "environment": "Production" } }),
    );
    let notification = verified(&pki, &body);
    assert_eq!(action_of(&notification), NotificationAction::NoPurchase);
}

#[test]
fn an_unknown_notification_type_is_observed_not_applied() {
    let pki = make_pki();
    let body = notification_body(
        &pki,
        "SOMETHING_NEW",
        None,
        Some(&transaction(json!({}))),
        None,
        json!({}),
    );
    let notification = verified(&pki, &body);
    assert_eq!(action_of(&notification), NotificationAction::Observe);
}
