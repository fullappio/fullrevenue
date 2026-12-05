//! The Stripe API layer: request URLs, form encoding, the web-billing and Connect calls, and the
//! error classification the receipt and notification paths depend on.

mod support;

use fr_stores::stripe::{
    BILLING_API_VERSION, CONNECT_HOST, CONNECT_SCOPE, PromotionTarget, STRIPE_API, StripeAuth,
    StripeCoupon, StripeErrorKind, StripeList, StripeMethod, StripeRequest, StripeResponse,
    account_request, api_url, cancel_subscription_request, checkout_session_request,
    classify_error, connect_authorize_url, connect_deauthorize_request, connect_token_request,
    create_account_link_request, create_account_request, create_checkout_session_request,
    create_coupon_request, create_customer_request, create_meter_event_request,
    create_portal_session_request, create_price_request, create_product_request,
    create_promotion_code_request, create_refund_request, customer_request, delete_coupon_request,
    encode_uri_component, expire_checkout_session_request, invoice_for_payment_intent_request,
    invoice_request, is_connected, is_test_key, json_id, list_open_checkout_sessions_request,
    list_subscriptions_request, missing_key_message, price_request, promotion_code_params,
    stripe_form, stripe_key_of, subscription_request, update_promotion_code_request,
};
use serde_json::json;
use support::stripe::KEY;

fn auth() -> StripeAuth<'static> {
    StripeAuth::new(KEY)
}

fn connected() -> StripeAuth<'static> {
    StripeAuth::with_account(KEY, Some("acct_1Connected"))
}

#[test]
fn the_base_url_and_encoding_follow_the_type_script() {
    assert_eq!(STRIPE_API, "https://api.stripe.com");
    assert_eq!(CONNECT_HOST, "https://connect.stripe.com");
    assert_eq!(CONNECT_SCOPE, "read_write");
    assert_eq!(
        api_url("/v1/coupons", &[("limit", "100".to_owned())]),
        "https://api.stripe.com/v1/coupons?limit=100"
    );
    assert_eq!(
        encode_uri_component("a b/c"),
        "a%20b%2Fc",
        "encodeURIComponent keeps -_.!~*'() and encodes the rest"
    );
    assert_eq!(
        encode_uri_component("a-b_c.d!e~f*g'h(i)"),
        "a-b_c.d!e~f*g'h(i)"
    );
    assert_eq!(encode_uri_component("é"), "%C3%A9");
}

#[test]
fn a_subscription_read_expands_the_invoice_discounts_and_currency_options() {
    let request = subscription_request(auth(), "sub_1TestSubscription");
    assert_eq!(request.method, StripeMethod::Get);
    assert_eq!(
        request.url,
        "https://api.stripe.com/v1/subscriptions/sub_1TestSubscription?expand%5B%5D=latest_invoice&expand%5B%5D=latest_invoice.discounts&expand%5B%5D=items.data.price.currency_options"
    );
    assert_eq!(request.secret_key, KEY);
    assert_eq!(request.body, None);
    assert_eq!(
        request.headers(),
        vec![
            ("authorization".to_owned(), format!("Bearer {KEY}")),
            ("accept".to_owned(), "application/json".to_owned()),
        ]
    );
}

#[test]
fn checkout_and_invoice_reads_expand_what_the_mapping_needs() {
    let request = checkout_session_request(auth(), "cs_test_pay");
    assert_eq!(
        request.url,
        "https://api.stripe.com/v1/checkout/sessions/cs_test_pay?expand%5B%5D=line_items"
    );
    let request = invoice_request(auth(), "in_1Test");
    assert_eq!(request.url, "https://api.stripe.com/v1/invoices/in_1Test");

    let request = invoice_for_payment_intent_request(auth(), "pi_1Life");
    assert_eq!(
        request.url,
        "https://api.stripe.com/v1/invoice_payments?payment%5Btype%5D=payment_intent&payment%5Bpayment_intent%5D=pi_1Life&limit=1"
    );
    let request = customer_request(auth(), "cus_1");
    assert_eq!(request.url, "https://api.stripe.com/v1/customers/cus_1");
}

#[test]
fn a_connected_call_sends_the_account_header() {
    let request = subscription_request(connected(), "sub_1");
    assert_eq!(request.account.as_deref(), Some("acct_1Connected"));
    assert_eq!(
        request.headers(),
        vec![
            ("authorization".to_owned(), format!("Bearer {KEY}")),
            ("accept".to_owned(), "application/json".to_owned()),
            ("stripe-account".to_owned(), "acct_1Connected".to_owned()),
        ]
    );
    // Only `acct_` values become a Stripe-Account header; surrounding spaces are trimmed.
    let request = subscription_request(StripeAuth::with_account(KEY, Some("cus_1")), "sub_1");
    assert_eq!(request.account, None);
    let request = subscription_request(
        StripeAuth::with_account(KEY, Some(" acct_1Trimmed ")),
        "sub_1",
    );
    assert_eq!(request.account.as_deref(), Some("acct_1Trimmed"));
}

#[test]
fn writes_carry_their_idempotency_key_and_method() {
    let request = create_customer_request(
        auth(),
        &json!({ "email": "buyer@example.com", "metadata": { "fullrevenue_user_id": "u1" } }),
        Some("fr-customer-u1"),
    );
    assert_eq!(request.method, StripeMethod::Post);
    assert_eq!(request.url, "https://api.stripe.com/v1/customers");
    assert_eq!(request.idempotency_key.as_deref(), Some("fr-customer-u1"));
    let body = request.body.as_deref().expect("a body");
    assert!(body.contains("email=buyer%40example.com"));
    assert!(body.contains("metadata%5Bfullrevenue_user_id%5D=u1"));
    assert!(request.headers().contains(&(
        "content-type".to_owned(),
        "application/x-www-form-urlencoded".to_owned()
    )));
    assert!(
        request
            .headers()
            .contains(&("idempotency-key".to_owned(), "fr-customer-u1".to_owned()))
    );

    let request = create_portal_session_request(
        auth(),
        &json!({ "customer": "cus_1", "return_url": "https://app.example.com/account" }),
    );
    assert_eq!(
        request.url,
        "https://api.stripe.com/v1/billing_portal/sessions"
    );
    let request = create_checkout_session_request(
        auth(),
        &json!({ "mode": "subscription", "customer": "cus_1" }),
        Some("fr-checkout-wco_1"),
    );
    assert_eq!(request.url, "https://api.stripe.com/v1/checkout/sessions");
    let request = expire_checkout_session_request(auth(), "cs_1");
    assert_eq!(request.method, StripeMethod::Post);
    assert_eq!(
        request.url,
        "https://api.stripe.com/v1/checkout/sessions/cs_1/expire"
    );
}

#[test]
fn coupons_and_promotion_codes_use_both_api_shapes() {
    let params = json!({
        "name": "Launch",
        "percent_off": 20,
        "duration": "once",
        "metadata": { "fullrevenue_discount": "dis_1" },
    });
    let request = create_coupon_request(auth(), &params, Some("fr-coupon-dis_1"));
    assert_eq!(request.url, "https://api.stripe.com/v1/coupons");
    let body = request.body.expect("a body");
    assert!(body.contains("percent_off=20"));
    assert!(body.contains("duration=once"));

    let request = delete_coupon_request(auth(), "SPRING");
    assert_eq!(request.method, StripeMethod::Delete);
    assert_eq!(request.url, "https://api.stripe.com/v1/coupons/SPRING");

    // API 2025-09-30 puts the coupon under `promotion`; older accounts refuse it and take `coupon`.
    let modern = promotion_code_params(
        "LAUNCH",
        true,
        PromotionTarget::Promotion("SPRING"),
        Some(1_800_000_000),
        Some(&json!({ "fullrevenue_discount": "dis_1" })),
    );
    assert_eq!(
        modern,
        json!({
            "code": "LAUNCH",
            "active": true,
            "promotion": { "type": "coupon", "coupon": "SPRING" },
            "expires_at": 1_800_000_000,
            "metadata": { "fullrevenue_discount": "dis_1" },
        })
    );
    let legacy = promotion_code_params(
        "LAUNCH",
        true,
        PromotionTarget::Coupon("SPRING"),
        None,
        None,
    );
    assert_eq!(
        legacy,
        json!({ "code": "LAUNCH", "active": true, "coupon": "SPRING" })
    );
    let request = create_promotion_code_request(auth(), &modern, Some("fr-promo-1"));
    assert_eq!(request.url, "https://api.stripe.com/v1/promotion_codes");
    assert!(
        request
            .body
            .expect("a body")
            .contains("promotion%5Bcoupon%5D=SPRING")
    );
    let request = update_promotion_code_request(auth(), "promo_1", false);
    assert_eq!(
        request.url,
        "https://api.stripe.com/v1/promotion_codes/promo_1"
    );
    assert_eq!(request.body.as_deref(), Some("active=false"));
}

#[test]
fn web_products_prices_meters_and_refunds_are_built_here() {
    let request = create_product_request(
        auth(),
        &json!({ "name": "Pro", "metadata": { "fullrevenue_project": "proj_1" } }),
        Some("fr-product-1"),
    );
    assert_eq!(request.url, "https://api.stripe.com/v1/products");
    let request = create_price_request(
        auth(),
        &json!({
            "product": "prod_1",
            "currency": "usd",
            "unit_amount": 999,
            "recurring": { "interval": "month", "interval_count": 1 },
        }),
        Some("fr-price-1"),
    );
    assert_eq!(request.url, "https://api.stripe.com/v1/prices");
    assert!(
        request
            .body
            .expect("a body")
            .contains("recurring%5Binterval%5D=month")
    );
    let request = price_request(auth(), "price_1");
    assert_eq!(request.url, "https://api.stripe.com/v1/prices/price_1");

    let request = create_meter_event_request(
        auth(),
        "fullrevenue_cloud_bill_cents",
        "cus_1",
        1234,
        "evt_1",
        1_800_000_000,
    );
    assert_eq!(
        request.url,
        "https://api.stripe.com/v1/billing/meter_events"
    );
    let body = request.body.expect("a body");
    assert!(body.contains("event_name=fullrevenue_cloud_bill_cents"));
    assert!(body.contains("payload%5Bstripe_customer_id%5D=cus_1"));
    assert!(body.contains("payload%5Bvalue%5D=1234"));
    assert!(body.contains("identifier=evt_1"));
    assert!(body.contains("timestamp=1800000000"));

    let request = cancel_subscription_request(auth(), "sub_1");
    assert_eq!(request.method, StripeMethod::Delete);
    assert_eq!(
        request.url,
        "https://api.stripe.com/v1/subscriptions/sub_1?prorate=false&invoice_now=false"
    );
    assert_eq!(request.body, None);

    let request = create_refund_request(
        auth(),
        &json!({ "charge": "ch_1", "amount": 999 }),
        Some("fr-refund-1"),
    );
    assert_eq!(request.url, "https://api.stripe.com/v1/refunds");
    assert_eq!(request.body.as_deref(), Some("amount=999&charge=ch_1"));
}

#[test]
fn list_requests_page_with_starting_after() {
    let request = list_subscriptions_request(auth(), "cus_1", None);
    assert_eq!(
        request.url,
        "https://api.stripe.com/v1/subscriptions?customer=cus_1&status=all&limit=100"
    );
    let request = list_subscriptions_request(auth(), "cus_1", Some("sub_2"));
    assert_eq!(
        request.url,
        "https://api.stripe.com/v1/subscriptions?customer=cus_1&status=all&starting_after=sub_2&limit=100"
    );
    let request = list_open_checkout_sessions_request(auth(), "cus_1");
    assert_eq!(
        request.url,
        "https://api.stripe.com/v1/checkout/sessions?customer=cus_1&status=open&limit=100"
    );
}

#[test]
fn forms_are_bracketed_like_stripe_documents() {
    let params = json!({
        "mode": "subscription",
        "line_items": [{ "price": "price_1", "quantity": 1 }],
        "metadata": { "app_user_id": "user one" },
        "active": true,
        "note": null,
    });
    assert_eq!(
        stripe_form(&params),
        "active=true&line_items%5B0%5D%5Bprice%5D=price_1&line_items%5B0%5D%5Bquantity%5D=1&metadata%5Bapp_user_id%5D=user+one&mode=subscription"
    );
    assert_eq!(stripe_form(&json!({})), "");
    assert_eq!(
        stripe_form(&json!({ "success_url": "https://x.test/s?co=1" })),
        "success_url=https%3A%2F%2Fx.test%2Fs%3Fco%3D1"
    );
}

#[test]
fn connect_oauth_and_account_links_use_the_platform_endpoints() {
    let url = connect_authorize_url(
        "ca_1",
        "proj.app.abc",
        "https://app.example.com/connect/stripe",
    );
    assert_eq!(
        url,
        "https://connect.stripe.com/oauth/authorize?response_type=code&client_id=ca_1&scope=read_write&state=proj.app.abc&redirect_uri=https%3A%2F%2Fapp.example.com%2Fconnect%2Fstripe&stripe_landing=login"
    );

    let request = connect_token_request("sk_platform", "ac_1");
    assert_eq!(request.method, StripeMethod::Post);
    assert_eq!(request.url, "https://connect.stripe.com/oauth/token");
    assert_eq!(
        request.body.as_deref(),
        Some("code=ac_1&grant_type=authorization_code")
    );
    assert_eq!(request.account, None);

    let request = connect_deauthorize_request("sk_platform", "ca_1", "acct_1");
    assert_eq!(request.url, "https://connect.stripe.com/oauth/deauthorize");
    assert_eq!(
        request.body.as_deref(),
        Some("client_id=ca_1&stripe_user_id=acct_1")
    );

    let request = account_request(auth(), "acct_1");
    assert_eq!(request.url, "https://api.stripe.com/v1/accounts/acct_1");
    let request = create_account_request(
        auth(),
        &json!({ "type": "standard", "email": "owner@scanner.example" }),
        Some("fr-connect-account-state"),
    );
    assert_eq!(request.url, "https://api.stripe.com/v1/accounts");
    assert_eq!(request.method, StripeMethod::Post);
    let request = create_account_link_request(
        auth(),
        "acct_1",
        "https://app.example.com/connect/stripe?state=st",
        "https://app.example.com/connect/stripe?state=st&refresh=1",
    );
    assert_eq!(request.url, "https://api.stripe.com/v1/account_links");
    let body = request.body.expect("a body");
    assert!(body.contains("account=acct_1"));
    assert!(body.contains("type=account_onboarding"));
    assert!(body.contains("return_url=https%3A%2F%2Fapp.example.com"));
}

#[test]
fn a_version_is_sent_when_the_caller_pins_one() {
    let mut request = StripeRequest {
        method: StripeMethod::Get,
        url: "https://api.stripe.com/v1/subscriptions/sub_1".to_owned(),
        secret_key: KEY.to_owned(),
        account: None,
        idempotency_key: None,
        api_version: Some(BILLING_API_VERSION.to_owned()),
        body: None,
    };
    assert!(
        request
            .headers()
            .contains(&("stripe-version".to_owned(), BILLING_API_VERSION.to_owned()))
    );
    // Debug never prints the key.
    let debug = format!("{request:?}");
    assert!(!debug.contains(KEY));
    assert!(debug.contains("<redacted>"));
    request.api_version = None;
    assert!(
        !request
            .headers()
            .iter()
            .any(|(header, _)| header == "stripe-version")
    );
}

#[test]
fn errors_classify_like_the_type_script() {
    let not_found = classify_error(
        404,
        &json!({ "error": { "type": "invalid_request_error", "code": "resource_missing", "message": "No such subscription: 'sub_x'" } }),
    );
    assert_eq!(not_found.kind, StripeErrorKind::NotFound);
    assert_eq!(not_found.status, 404);
    assert_eq!(not_found.code.as_deref(), Some("resource_missing"));
    assert_eq!(not_found.message, "No such subscription: 'sub_x'");

    // The object exists in the other mode: a credentials problem, not a bad receipt.
    let other_mode = classify_error(
        404,
        &json!({ "error": { "type": "invalid_request_error", "code": "resource_missing", "message": "No such subscription: 'sub_live'; a similar object exists in live mode, but a test mode key was used to make this request." } }),
    );
    assert_eq!(other_mode.kind, StripeErrorKind::Credentials);
    assert_eq!(
        other_mode.message,
        "This purchase is in live mode, but the app's Stripe key is a test mode key. Use a live mode key for this app. Stripe said: No such subscription: 'sub_live'; a similar object exists in live mode, but a test mode key was used to make this request."
    );

    for (status, kind) in [
        (401, StripeErrorKind::Credentials),
        (403, StripeErrorKind::Credentials),
        (400, StripeErrorKind::Invalid),
        (402, StripeErrorKind::Invalid),
        (429, StripeErrorKind::Transient),
        (500, StripeErrorKind::Transient),
        (503, StripeErrorKind::Transient),
    ] {
        let error = classify_error(status, &json!({ "error": { "message": "busy" } }));
        assert_eq!(error.kind, kind, "{status}");
        assert_eq!(error.message, "busy");
    }
    let fallback = classify_error(502, &json!({}));
    assert_eq!(fallback.message, "Stripe answered 502");
    assert_eq!(fallback.kind, StripeErrorKind::Transient);
}

#[test]
fn rc_answers_never_hide_a_temporary_failure() {
    let invalid = classify_error(404, &json!({ "error": { "message": "No such invoice" } }));
    assert_eq!(invalid.rc_answer().status, 400);
    assert_eq!(invalid.rc_answer().code, 7103);
    assert_eq!(invalid.rc_answer().message, "Stripe: No such invoice");

    let credentials = classify_error(401, &json!({ "error": { "message": "Invalid API Key" } }));
    assert_eq!(credentials.rc_answer().status, 500);
    assert_eq!(credentials.rc_answer().code, 7101);
    assert_eq!(
        credentials.rc_answer().message,
        "Stripe credentials problem: Invalid API Key"
    );

    let transient = classify_error(500, &json!({ "error": { "message": "busy" } }));
    assert_eq!(transient.rc_answer().status, 503);
    assert_eq!(transient.rc_answer().code, 7101);
    assert_eq!(
        transient.rc_answer().message,
        "Stripe is temporarily unavailable: busy. Try again later."
    );
}

#[test]
fn keys_modes_and_messages_are_the_type_scripts() {
    assert_eq!(
        stripe_key_of(&json!({ "stripe_secret_key": " rk_test_1 " })).as_deref(),
        Some("rk_test_1")
    );
    assert_eq!(stripe_key_of(&json!({ "stripe_secret_key": "   " })), None);
    assert_eq!(stripe_key_of(&json!({})), None);
    assert!(is_test_key("rk_test_1"));
    assert!(is_test_key("sk_test_1"));
    assert!(!is_test_key("rk_live_1"));
    assert!(!is_test_key("pk_test_1"));
    assert!(is_connected(&json!({ "stripe_connected": true })));
    assert!(!is_connected(&json!({ "stripe_connected": "true" })));
    assert_eq!(
        missing_key_message(&json!({})),
        "This Stripe app has no API key yet. Add a restricted key in the app's settings."
    );
    assert!(
        missing_key_message(&json!({ "stripe_connected": true }))
            .contains("FULLREVENUE_STRIPE_CONNECT_SECRET_KEY")
    );
}

#[test]
fn json_ids_read_both_shapes_and_null() {
    assert_eq!(json_id(Some(&json!("cus_1"))).as_deref(), Some("cus_1"));
    assert_eq!(
        json_id(Some(&json!({ "id": "cus_1" }))).as_deref(),
        Some("cus_1")
    );
    assert_eq!(json_id(Some(&json!(null))), None);
    assert_eq!(json_id(Some(&json!(1))), None);
    assert_eq!(json_id(None), None);
}

#[test]
fn responses_decode_json_or_nothing() {
    let response = StripeResponse::json(
        200,
        r#"{"object":"list","data":[{"id":"SPRING","percent_off":20}],"has_more":false}"#,
    );
    let list: StripeList<StripeCoupon> = response.parse().expect("a list");
    assert_eq!(list.data.len(), 1);
    assert_eq!(list.data[0].id, "SPRING");
    assert_eq!(list.data[0].percent_off, Some(20.0));
    assert!(!list.has_more);
    assert!(response.json_value().is_some());
    assert!(StripeResponse::empty(204).json_value().is_none());
    assert!(StripeResponse::json(200, "not json").json_value().is_none());
}
