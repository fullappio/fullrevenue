//! Ported from the webhook and Connect cases of `apps/server/test/stripe.test.ts` and
//! `apps/server/test/stripe-connect.test.ts`: event parsing, dedupe keys, the answers Stripe retries
//! on, and the platform endpoint's account, mode and deauthorization routing.

mod support;

use fr_core::Environment;
use fr_stores::stripe::{
    CONNECT_TEMPORARY_FAILURE, CONNECTED_APP_MESSAGE, ConnectAnswer, ConnectMode, EventKind,
    INVALID_NOTIFICATION_SUFFIX, MAX_BODY, NO_SECRET_MESSAGE, NotificationAnswer,
    NotificationStatus, STORE_PROBLEM_MESSAGE, account_updated, connect_account,
    connect_notification_id, deauthorization_application_id, disconnected_answer, duplicate,
    event_environment, event_kind, event_time, failure_for, forward_headers,
    hosted_checkout_answer, hosted_checkout_session_id, invalid_notification_id,
    is_account_updated, is_deauthorized, is_foreign_deauthorization, is_platform_event,
    joined_status, mode_accepts, notification_id, notification_record, object_id, object_metadata,
    parse_event, platform_answer, record_environment, success, targets_answer, truncate_body,
    unknown_account_answer, webhook_secret,
};
use serde_json::json;
use support::stripe::{WHSEC, at, connect_event, event, event_at, t0};

#[test]
fn an_event_is_a_json_object_with_a_string_id_and_type() {
    let raw = r#"{"id":"evt_1","type":"invoice.paid","created":1788264000,"livemode":false,"data":{"object":{"id":"in_1"}}}"#;
    let parsed = parse_event(raw).expect("an event");
    assert_eq!(parsed.id, "evt_1");
    assert_eq!(parsed.event_type, "invoice.paid");
    assert_eq!(parsed.livemode, Some(false));
    assert_eq!(object_id(&parsed), Some("in_1"));

    assert!(parse_event("not json").is_none());
    assert!(parse_event("[1,2,3]").is_none());
    assert!(parse_event(r#"{"type":"invoice.paid"}"#).is_none());
    assert!(parse_event(r#"{"id":"evt_1"}"#).is_none());
    assert!(parse_event(r#"{"id":1,"type":"invoice.paid"}"#).is_none());
    // Data is optional, like `event.data?.object` in the TypeScript.
    assert!(parse_event(r#"{"id":"evt_1","type":"ping"}"#).is_some());
}

#[test]
fn an_event_kind_names_its_family() {
    assert_eq!(
        event_kind("customer.subscription.updated"),
        EventKind::Subscription
    );
    assert_eq!(event_kind("invoice.payment_failed"), EventKind::Invoice);
    assert_eq!(
        event_kind("checkout.session.completed"),
        EventKind::CheckoutSession
    );
    assert_eq!(event_kind("charge.refunded"), EventKind::Charge);
    assert_eq!(event_kind("account.updated"), EventKind::AccountUpdated);
    assert_eq!(
        event_kind("account.application.deauthorized"),
        EventKind::AccountDeauthorized
    );
    assert_eq!(event_kind("customer.created"), EventKind::Other);
    assert_eq!(event_kind("ping"), EventKind::Other);
}

#[test]
fn a_dedupe_key_is_one_row_per_app_and_event() {
    assert_eq!(
        notification_id("app_stripe", "evt_1"),
        "stripe_app_stripe_evt_1"
    );
    assert_eq!(
        invalid_notification_id("app_stripe", "uuid"),
        format!("stripe_app_stripe_{INVALID_NOTIFICATION_SUFFIX}_uuid")
    );
    // The app's endpoint and the Connect endpoint share the key: a copy to both is one row.
    assert_eq!(
        connect_notification_id("app_stripe", "evt_1"),
        notification_id("app_stripe", "evt_1")
    );
}

#[test]
fn a_notification_row_records_its_type_subtype_and_environment() {
    let event = event_at(
        "invoice.paid",
        json!({ "id": "in_1", "object": "invoice" }),
        t0(),
        false,
    );
    let record = notification_record("app_stripe", &event);
    assert_eq!(record.id, "stripe_app_stripe_evt_1Test");
    assert_eq!(record.event_type, "invoice.paid");
    assert_eq!(record.subtype.as_deref(), Some("in_1"));
    assert_eq!(record.environment, Environment::Sandbox);
    assert_eq!(event_environment(&event), Environment::Sandbox);
    assert_eq!(record_environment(&event, false), Environment::Sandbox);
    assert_eq!(record_environment(&event, true), Environment::Sandbox);

    let live = event_at("invoice.paid", json!({ "id": "in_1" }), t0(), true);
    assert_eq!(event_environment(&live), Environment::Production);
    assert_eq!(record_environment(&live, false), Environment::Production);
    // A sandbox purchase on a live-mode event still records sandbox.
    assert_eq!(record_environment(&live, true), Environment::Sandbox);
}

#[test]
fn a_hosted_checkout_completion_is_recognized_by_its_metadata() {
    let completion = event(
        "checkout.session.completed",
        json!({ "id": "cs_1", "metadata": { "fr_checkout": "wco_1" } }),
    );
    assert_eq!(hosted_checkout_session_id(&completion), Some("cs_1"));
    let async_paid = event(
        "checkout.session.async_payment_succeeded",
        json!({ "id": "cs_2", "metadata": { "fr_checkout": "wco_2" } }),
    );
    assert_eq!(hosted_checkout_session_id(&async_paid), Some("cs_2"));
    // A Stripe Checkout Session that is not FullRevenue's.
    let plain = event(
        "checkout.session.completed",
        json!({ "id": "cs_3", "metadata": {} }),
    );
    assert_eq!(hosted_checkout_session_id(&plain), None);
    // Another event with the metadata is not a checkout completion.
    let other = event(
        "customer.subscription.updated",
        json!({ "id": "sub_1", "metadata": { "fr_checkout": "wco_1" } }),
    );
    assert_eq!(hosted_checkout_session_id(&other), None);
    assert_eq!(
        object_metadata(&completion)
            .and_then(|metadata| metadata.get("fr_checkout"))
            .and_then(|value| value.as_str()),
        Some("wco_1")
    );
    assert_eq!(object_metadata(&plain).map(|m| m.len()), Some(0));
}

#[test]
fn an_events_time_is_its_creation_or_now() {
    let event = event_at("invoice.paid", json!({ "id": "in_1" }), at(5), true);
    assert_eq!(event_time(&event, t0()), at(5));
    let mut no_created = event;
    no_created.created = None;
    assert_eq!(event_time(&no_created, t0()), t0());
}

#[test]
fn the_signing_secret_is_saved_trimmed() {
    assert_eq!(
        webhook_secret(&json!({ "stripe_webhook_secret": format!("  {WHSEC}  ") })).as_deref(),
        Some(WHSEC)
    );
    assert_eq!(webhook_secret(&json!({})), None);
    assert_eq!(
        webhook_secret(&json!({ "stripe_webhook_secret": "   " })),
        None
    );
    assert_eq!(webhook_secret(&json!({ "stripe_webhook_secret": 1 })), None);
    assert!(CONNECTED_APP_MESSAGE.contains("Connect endpoint"));
    assert!(NO_SECRET_MESSAGE.contains("whsec_"));
}

#[test]
fn a_stored_body_is_cut_at_sixty_four_thousand_characters() {
    let long = "é".repeat(MAX_BODY + 10);
    assert_eq!(truncate_body(&long).chars().count(), MAX_BODY);
    assert_eq!(truncate_body("short"), "short");
}

#[test]
fn a_forwarded_event_keeps_stripes_signature() {
    assert_eq!(
        forward_headers(Some("t=1,v1=abc")),
        vec![("stripe-signature".to_owned(), "t=1,v1=abc".to_owned())]
    );
    assert!(forward_headers(None).is_empty());
}

#[test]
fn failures_answer_as_the_type_script_does() {
    let not_found = fr_stores::stripe::StripeApiError::not_found("No such subscription");
    let failure = failure_for(&not_found);
    assert_eq!(
        failure.answer,
        NotificationAnswer::Status(NotificationStatus::Invalid)
    );
    assert_eq!(failure.answer.http_status(), 200);
    assert_eq!(failure.record_error, "Stripe: No such subscription");
    assert!(failure.processed_at);
    assert!(!failure.credential_failure);

    let invalid = fr_stores::stripe::StripeApiError::invalid("bad parameter");
    assert!(failure_for(&invalid).processed_at);

    let credentials = fr_stores::stripe::StripeApiError::credentials("bad key");
    let failure = failure_for(&credentials);
    assert_eq!(failure.answer, NotificationAnswer::StoreProblem);
    assert_eq!(failure.answer.http_status(), 500);
    assert_eq!(failure.record_error, "bad key");
    assert!(!failure.processed_at);
    assert!(failure.credential_failure);

    let transient = fr_stores::stripe::StripeApiError::transient("busy");
    let failure = failure_for(&transient);
    assert_eq!(failure.answer, NotificationAnswer::StoreProblem);
    assert!(!failure.credential_failure);
}

#[test]
fn answers_are_the_bodies_stripe_reads() {
    assert_eq!(
        success(NotificationStatus::Processed).body(),
        json!({ "status": "processed" })
    );
    assert_eq!(duplicate().body(), json!({ "status": "duplicate" }));
    assert_eq!(
        hosted_checkout_answer(true).body(),
        json!({ "status": "processed" })
    );
    assert_eq!(
        hosted_checkout_answer(false).body(),
        json!({ "status": "ignored" })
    );
    let problem = NotificationAnswer::StoreProblem;
    assert_eq!(problem.http_status(), 500);
    assert_eq!(
        problem.body(),
        json!({ "code": 7101, "message": STORE_PROBLEM_MESSAGE })
    );
    assert_eq!(
        NotificationStatus::UnknownPurchase.as_str(),
        "unknown_purchase"
    );
    assert_eq!(NotificationStatus::Duplicate.as_str(), "duplicate");
}

#[test]
fn connect_events_need_a_well_formed_account() {
    let with_account = connect_event(
        Some("acct_1Abc123"),
        "invoice.paid",
        json!({ "id": "in_1" }),
    );
    assert_eq!(connect_account(&with_account), Some("acct_1Abc123"));
    assert!(!is_platform_event(&with_account));

    for bad in ["acct_", "acct_1-2", "cus_1"] {
        let event = connect_event(Some(bad), "invoice.paid", json!({}));
        assert_eq!(connect_account(&event), None, "{bad}");
    }
    let platform = connect_event(None, "invoice.paid", json!({}));
    assert_eq!(connect_account(&platform), None);
    assert!(is_platform_event(&platform));
}

#[test]
fn a_connection_routes_only_its_own_mode() {
    assert_eq!(ConnectMode::of(&json!({})), ConnectMode::Live);
    assert_eq!(
        ConnectMode::of(&json!({ "stripe_connect_mode": "test" })),
        ConnectMode::Test
    );
    assert_eq!(
        ConnectMode::of(&json!({ "stripe_connect_mode": "other" })),
        ConnectMode::Live
    );
    assert_eq!(ConnectMode::Live.as_str(), "live");
    assert_eq!(ConnectMode::Test.to_string(), "test");

    assert!(mode_accepts(Some(true), ConnectMode::Live));
    assert!(!mode_accepts(Some(false), ConnectMode::Live));
    assert!(mode_accepts(Some(false), ConnectMode::Test));
    assert!(mode_accepts(None, ConnectMode::Test));
}

#[test]
fn deauthorization_names_the_application_not_the_account() {
    let event = connect_event(
        Some("acct_1"),
        "account.application.deauthorized",
        json!({ "id": "ca_OurClient", "object": "application" }),
    );
    assert!(is_deauthorized(&event));
    assert_eq!(deauthorization_application_id(&event), Some("ca_OurClient"));
    assert!(!is_foreign_deauthorization(&event, Some("ca_OurClient")));
    assert!(is_foreign_deauthorization(&event, Some("ca_Other")));
    assert!(!is_foreign_deauthorization(&event, None));
    let account_updated = connect_event(
        Some("acct_1"),
        "account.updated",
        json!({ "id": "acct_1", "charges_enabled": true }),
    );
    assert!(is_account_updated(&account_updated));
    assert!(!is_deauthorized(&account_updated));
    assert!(!is_foreign_deauthorization(
        &account_updated,
        Some("ca_Other")
    ));
    // A deauthorization whose application is not a `ca_` id is not another platform's.
    let odd = connect_event(
        Some("acct_1"),
        "account.application.deauthorized",
        json!({ "id": "acct_1" }),
    );
    assert!(!is_foreign_deauthorization(&odd, Some("ca_Other")));
}

#[test]
fn account_updated_reads_the_onboarding_fields() {
    let status = account_updated(&json!({
        "charges_enabled": false,
        "details_submitted": true,
        "email": "owner@scanner.example",
    }));
    assert_eq!(status.charges_enabled, Some(false));
    assert_eq!(status.details_submitted, Some(true));
    assert_eq!(status.email.as_deref(), Some("owner@scanner.example"));
    assert_eq!(
        account_updated(&json!({ "charges_enabled": "yes" })),
        fr_stores::stripe::account_updated(&json!({}))
    );
}

#[test]
fn the_connect_endpoint_answers_one_or_several_apps() {
    assert_eq!(
        targets_answer(&["processed"], false),
        ConnectAnswer::Status("processed".to_owned())
    );
    assert_eq!(
        targets_answer(&["processed", "other_mode"], false).status(),
        Some("processed,other_mode")
    );
    assert_eq!(
        targets_answer(&["processed"], true),
        ConnectAnswer::StoreProblem
    );
    assert_eq!(
        ConnectAnswer::StoreProblem.body(),
        json!({ "code": 7101, "message": CONNECT_TEMPORARY_FAILURE })
    );
    assert_eq!(platform_answer().body(), json!({ "status": "ignored" }));
    assert_eq!(
        unknown_account_answer().body(),
        json!({ "status": "unknown_account" })
    );
    assert_eq!(
        disconnected_answer().body(),
        json!({ "status": "disconnected" })
    );
    assert_eq!(joined_status(&["a", "b"]), "a,b");
    assert_eq!(joined_status(&["a"]), "a");
    assert_eq!(joined_status(&[]), "");
}
