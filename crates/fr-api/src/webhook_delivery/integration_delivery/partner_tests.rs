//! The partner payload goldens: the exact requests the TypeScript tests assert
//! (`packages/core/test/integrations.test.ts` and the Batch D partner suites), the skip rules, the
//! event filters and the answer checks.
//!
//! The fixtures are the TypeScript tests' own: one App Store purchase with its subscriber
//! attributes, and the settings and secrets each partner's section configures. Bodies are compared
//! as JSON values (the member order differs, see [`super::common`]); URLs, methods, headers, the
//! request name and the values scrubbed from the delivery log are compared exactly.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use serde_json::{Map, Value, json};

use super::builders::catalog;
use super::common::Event;
use super::{BuildInput, EventContext, Plan, build};

fn at(key: &str, value: &str) -> (String, Value) {
    (
        key.to_owned(),
        json!({ "value": value, "updated_at_ms": 1_789_990_000_000i64 }),
    )
}

/// The TypeScript tests' `purchase`: an App Store monthly subscription, production.
fn purchase() -> Event {
    let mut event = Map::new();
    event.insert(
        "id".to_owned(),
        json!("5E7B1C2A-1111-4222-8333-444455556666"),
    );
    event.insert("type".to_owned(), json!("INITIAL_PURCHASE"));
    event.insert("event_timestamp_ms".to_owned(), json!(1_790_000_000_000i64));
    event.insert("app_id".to_owned(), json!("app_ios"));
    event.insert("app_user_id".to_owned(), json!("user_42"));
    event.insert(
        "original_app_user_id".to_owned(),
        json!("$RCAnonymousID:abc"),
    );
    event.insert(
        "aliases".to_owned(),
        json!(["$RCAnonymousID:abc", "user_42"]),
    );
    event.insert("product_id".to_owned(), json!("pro_monthly"));
    event.insert("period_type".to_owned(), json!("NORMAL"));
    event.insert("purchased_at_ms".to_owned(), json!(1_790_000_000_000i64));
    event.insert("expiration_at_ms".to_owned(), json!(1_792_592_000_000i64));
    event.insert("environment".to_owned(), json!("PRODUCTION"));
    event.insert("entitlement_id".to_owned(), Value::Null);
    event.insert("entitlement_ids".to_owned(), json!(["pro"]));
    event.insert("presented_offering_id".to_owned(), json!("default"));
    event.insert("transaction_id".to_owned(), json!("2000000111"));
    event.insert("original_transaction_id".to_owned(), json!("2000000111"));
    event.insert("is_family_share".to_owned(), json!(false));
    event.insert("country_code".to_owned(), json!("DE"));
    event.insert("currency".to_owned(), json!("EUR"));
    event.insert("price".to_owned(), json!(10.79));
    event.insert("price_in_purchased_currency".to_owned(), json!(9.99));
    let attributes = [
        at("$email", " Wren@Example.com "),
        at("$phoneNumber", "+1 (555) 010-0199"),
        at("$appsflyerId", "1700000000000-1234567"),
        at("$adjustId", "adid_9f8e"),
        at("$fbAnonId", "XZ1A2B3C"),
        at("$idfa", "AEBE52E7-03EE-455A-B3C4-E57283966239"),
        at("$idfv", "7B4E1C2A-19F2-4E0B-9C0F-2D4A7B1E9A11"),
        at("$ip", "203.0.113.7"),
        at("$attConsentStatus", "authorized"),
        at("$firebaseAppInstanceId", "f1rebase-instance"),
    ]
    .into_iter()
    .collect();
    event.insert(
        "subscriber_attributes".to_owned(),
        Value::Object(attributes),
    );
    event.insert("store".to_owned(), json!("APP_STORE"));
    event.insert("takehome_percentage".to_owned(), json!(0.7));
    event.insert("tax_percentage".to_owned(), json!(0));
    event.insert("commission_percentage".to_owned(), json!(0.3));
    event.insert("offer_code".to_owned(), Value::Null);
    event
}

/// The same purchase with the attributes the remaining partners match on.
fn purchase_with_ids() -> Event {
    let mut event = purchase();
    let attributes = event
        .get_mut("subscriber_attributes")
        .and_then(Value::as_object_mut)
        .expect("attributes");
    for (key, value) in [
        at("$telemetryDeckUserId", "td-user-hash"),
        at("$kochavaDeviceId", "kochava-device"),
        at("$singularDeviceId", "singular-device"),
        at("$tenjinId", "tenjin-install"),
        at("$appleAdsCampaignId", "1234567890"),
        at("$onesignalUserId", "9f8e7d6c-5b4a-4321-8765-43210fedcba9"),
    ] {
        attributes.insert(key, value);
    }
    event
}

fn now() -> DateTime<Utc> {
    DateTime::parse_from_rfc3339("2026-09-21T14:13:21Z")
        .expect("fixed time")
        .with_timezone(&Utc)
}

fn context() -> EventContext {
    EventContext {
        project_id: Some("proj1".to_owned()),
        dashboard_url: Some("https://up.vocostar.com".to_owned()),
        bundle_id: Some("com.example.scanner".to_owned()),
        app_version: Some("3.4.1".to_owned()),
        platform_version: Some("18.5".to_owned()),
        platform: None,
        locale: Some("en_US".to_owned()),
        access_token: Some("ya29.token".to_owned()),
    }
}

/// The settings and secrets each partner's section configures.
fn config(kind: &str) -> (Map<String, Value>, BTreeMap<String, String>) {
    let mut settings = Map::new();
    let mut secrets = BTreeMap::new();
    let mut set = |key: &str, value: Value| {
        settings.insert(key.to_owned(), value);
    };
    let mut secret = |key: &str, value: &str| {
        secrets.insert(key.to_owned(), value.to_owned());
    };
    match kind {
        "slack" => secret(
            "webhook_url",
            "https://hooks.slack.com/services/T000/B000/XXXX",
        ),
        "segment" => {
            set("region", json!("us"));
            secret("write_key", "wk_live_123");
        }
        "amplitude" => {
            set("region", json!("eu"));
            secret("api_key", "amp_key");
            secret("sandbox_api_key", "amp_sandbox");
        }
        "mixpanel" => secret("project_token", "mp_token"),
        "posthog" => {
            set("region", json!("eu"));
            secret("api_key", "phc_live");
        }
        "firebase" => {
            set("ios_firebase_app_id", json!("1:123:ios:abc"));
            set("android_firebase_app_id", json!("1:123:android:def"));
            secret("ios_api_secret", "ga_ios");
            secret("android_api_secret", "ga_android");
        }
        "bigquery" => {
            set("project_id", json!("acme-data"));
            set("dataset_id", json!("revenue"));
        }
        "appsflyer" => {
            set("ios_app_id", json!("id123456789"));
            set("android_app_id", json!("com.example.scanner"));
            secret("dev_key", "af_dev_key");
        }
        "adjust" => {
            set("ios_app_token", json!("ios_app_tok"));
            set("android_app_token", json!("and_app_tok"));
            set(
                "event_tokens",
                json!({
                    "initial_purchase": "ev_ip", "trial_started": "ev_ts", "trial_converted": "ev_tc",
                    "renewal": "ev_rn", "cancellation": "ev_cn", "expiration": "ev_ex",
                }),
            );
            secret("oauth_token", "adj_oauth");
        }
        "meta" => {
            set("dataset_id", json!("1234567890"));
            secret("access_token", "EAAB_token");
        }
        "mparticle" => {
            secret("api_key", "mp_key");
            secret("api_secret", "mp_secret");
        }
        "statsig" => secret("server_secret", "secret-statsig"),
        "telemetrydeck" => set("app_id", json!("TD-APP")),
        "superwall" => secret("webhook_url", "https://superwall.test/hook"),
        "appstack" => {
            set("webhook_url", json!("https://api.event.appstack.tech/x"));
            secret("authorization", "Bearer appstack-token");
        }
        "solarengine" => secret("webhook_url", "https://solarengine.test/hook"),
        "splitmetrics" => secret("webhook_url", "https://splitmetrics.test/hook"),
        "asapty" => set("asapty_id", json!("asapty-1")),
        "branch" => secret("branch_key", "key_live_x"),
        "google_tag_manager" => {
            set("server_container_url", json!("https://sgtm.example.com"));
            set("measurement_id", json!("G-ABC123"));
        }
        "kochava" => set("ios_app_guid", json!("kocom-ios")),
        "airbridge" => {
            set("app_name", json!("testapp"));
            secret("api_token", "airbridge-token");
        }
        "singular" => secret("sdk_key", "singular-sdk"),
        "tenjin" => secret("ios_sdk_key", "tenjin-ios"),
        "airship" => {
            set("app_key", json!("airship-app"));
            secret("token", "airship-token");
        }
        "braze" => {
            set("rest_endpoint", json!("https://rest.iad-01.braze.com"));
            secret("api_key", "braze-key");
        }
        "clevertap" => {
            set("account_id", json!("ct-account"));
            secret("passcode", "ct-passcode");
        }
        "customerio" => {
            set("site_id", json!("cio-site"));
            secret("api_key", "cio-key");
        }
        "discord" => secret(
            "webhook_url",
            "https://discord.com/api/webhooks/123456789/abcdef-token",
        ),
        "intercom" => secret("access_token", "intercom-token"),
        "iterable" => secret("api_key", "iterable-key"),
        "onesignal" => {
            set("app_id", json!("00000000-0000-0000-0000-000000000000"));
            secret("api_key", "onesignal-key");
        }
        _ => {}
    }
    (settings, secrets)
}

fn plan(kind: &str, event: &Event) -> Plan {
    plan_with(kind, event, &context())
}

fn plan_with(kind: &str, event: &Event, context: &EventContext) -> Plan {
    let (settings, secrets) = config(kind);
    let names = Map::new();
    let input = BuildInput {
        kind,
        event,
        settings: &settings,
        secrets: &secrets,
        event_names: &names,
        context,
        now: now(),
    };
    build(kind, &input)
}

/// The parsed body of the first request of a sending plan.
fn body(plan: &Plan) -> Value {
    let Plan::Send { requests, .. } = plan else {
        panic!("the plan skips");
    };
    serde_json::from_str(&requests[0].body).expect("a JSON body")
}

fn sent(plan: &Plan) -> (&str, &[super::OutRequest]) {
    match plan {
        Plan::Send { name, requests, .. } => (name.as_str(), requests),
        Plan::Skip(reason) => panic!("the plan skips: {reason}"),
    }
}

fn skip_reason(plan: &Plan) -> &str {
    match plan {
        Plan::Skip(reason) => reason,
        Plan::Send { .. } => panic!("the plan sends"),
    }
}

// ---- Exact requests -------------------------------------------------------------------------

#[test]
fn slack_posts_the_typescript_message() {
    let plan = plan("slack", &purchase());
    let (name, requests) = sent(&plan);
    assert_eq!(name, "initial_purchase");
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].method, "POST");
    assert_eq!(
        requests[0].url,
        "https://hooks.slack.com/services/T000/B000/XXXX"
    );
    assert_eq!(
        requests[0].headers,
        vec![("content-type".to_owned(), "application/json".to_owned())]
    );
    assert_eq!(
        body(&plan),
        json!({
            "text": "Customer user_42 started a subscription: pro_monthly ($10.79).",
            "username": "FullRevenue",
            "attachments": [{
                "fallback": "Customer user_42 started a subscription: pro_monthly ($10.79).",
                "color": "#5F822B",
                "ts": 1_790_000_000i64,
                "fields": [
                    { "value": "Customer <https://up.vocostar.com/projects/proj1/customers/user_42|user_42> started a subscription." },
                    { "title": "Product", "value": "pro_monthly", "short": true },
                    { "title": "Revenue", "value": "$10.79", "short": true },
                    { "title": "Store", "value": "APP_STORE", "short": true },
                    { "title": "Country", "value": "DE", "short": true },
                ],
            }],
        })
    );
    // The webhook URL is itself a secret: the log keeps only the placeholder.
    let Plan::Send { redact, .. } = &plan else {
        unreachable!()
    };
    assert_eq!(
        redact,
        &vec!["https://hooks.slack.com/services/T000/B000/XXXX".to_owned()]
    );
}

#[test]
fn slack_words_refunds_and_escapes_customer_ids() {
    let mut refund = purchase();
    refund.insert("type".to_owned(), json!("CANCELLATION"));
    refund.insert("cancel_reason".to_owned(), json!("CUSTOMER_SUPPORT"));
    refund.insert("price".to_owned(), json!(-10.79));
    let refund_plan = plan("slack", &refund);
    let (name, _) = sent(&refund_plan);
    assert_eq!(name, "refund");
    let refund_body = body(&refund_plan);
    assert_eq!(
        refund_body["text"],
        json!("Customer user_42 was refunded: pro_monthly (-$10.79).")
    );
    assert_eq!(refund_body["attachments"][0]["color"], json!("#C2410C"));

    let mut injected = purchase();
    injected.insert("app_user_id".to_owned(), json!("<!channel>"));
    injected.insert("product_id".to_owned(), json!("<https://x.example|win>"));
    let injected_plan = plan("slack", &injected);
    assert_eq!(
        body(&injected_plan)["text"],
        json!(
            "Customer &lt;!channel&gt; started a subscription: &lt;https://x.example|win&gt; ($10.79)."
        )
    );
}

#[test]
fn segment_tracks_and_identifies_with_basic_auth() {
    let plan = plan("segment", &purchase());
    let (name, requests) = sent(&plan);
    assert_eq!(name, "rc_initial_purchase_event");
    assert_eq!(
        requests
            .iter()
            .map(|request| (
                request.method,
                request.url.as_str(),
                request.headers[1].1.as_str()
            ))
            .collect::<Vec<_>>(),
        vec![
            (
                "POST",
                "https://api.segment.io/v1/track",
                "Basic d2tfbGl2ZV8xMjM6"
            ),
            (
                "POST",
                "https://api.segment.io/v1/identify",
                "Basic d2tfbGl2ZV8xMjM6"
            ),
        ]
    );
    let context = json!({
        "environment": "production",
        "library": { "name": "FullRevenue Segment events", "version": "1.0" },
    });
    assert_eq!(
        body(&plan),
        json!({
            "userId": "user_42",
            "event": "rc_initial_purchase_event",
            "context": context,
            "timestamp": "2026-09-21T14:13:20.000Z",
            "messageId": "5E7B1C2A-1111-4222-8333-444455556666",
            "properties": {
                "revenue": 10.79, "currency": "USD", "price_in_purchased_currency": 9.99,
                "purchased_currency": "EUR", "store": "APP_STORE", "product_id": "pro_monthly",
                "entitlement": "pro", "entitlements": ["pro"],
                "purchased_at": 1_790_000_000i64, "expires_at": 1_792_592_000i64,
                "period_type": "NORMAL", "environment": "PRODUCTION",
                "presented_offering_id": "default", "transaction_id": "2000000111",
                "original_transaction_id": "2000000111", "app_user_id": "user_42",
                "original_app_user_id": "$RCAnonymousID:abc", "aliases": ["$RCAnonymousID:abc", "user_42"],
                "app_id": "app_ios", "country_code": "DE",
                "subscriber_attributes": purchase()["subscriber_attributes"],
            },
        })
    );
    let identify: Value = serde_json::from_str(&requests[1].body).expect("the identify body");
    assert_eq!(
        identify,
        json!({
            "userId": "user_42",
            "traits": {
                "last_seen_app_user_id": "user_42",
                "aliases": ["$RCAnonymousID:abc", "user_42"],
                "rc_subscription_status": "active",
            },
            "context": context,
            "timestamp": "2026-09-21T14:13:20.000Z",
            "messageId": "5E7B1C2A-1111-4222-8333-444455556666-identify",
        })
    );
}

#[test]
fn segment_sends_an_anonymous_id_when_asked() {
    let mut anonymous = purchase();
    anonymous.insert("app_user_id".to_owned(), json!("$RCAnonymousID:abc"));
    let (settings, secrets) = config("segment");
    let mut settings = settings;
    settings.insert("anonymous_id".to_owned(), json!(true));
    let names = Map::new();
    let context = context();
    let input = BuildInput {
        kind: "segment",
        event: &anonymous,
        settings: &settings,
        secrets: &secrets,
        event_names: &names,
        context: &context,
        now: now(),
    };
    let plan = build("segment", &input);
    assert_eq!(body(&plan)["anonymousId"], json!("$RCAnonymousID:abc"));
    assert!(body(&plan).get("userId").is_none());
}

#[test]
fn amplitude_posts_the_http_v2_event() {
    let plan = plan("amplitude", &purchase());
    let (name, requests) = sent(&plan);
    assert_eq!(name, "rc_initial_purchase_event");
    assert_eq!(requests[0].url, "https://api.eu.amplitude.com/2/httpapi");
    assert_eq!(body(&plan)["api_key"], json!("amp_key"));
    let event = &body(&plan)["events"][0];
    assert_eq!(event["user_id"], json!("user_42"));
    assert_eq!(event["event_type"], json!("rc_initial_purchase_event"));
    assert_eq!(event["time"], json!(1_790_000_000_000i64));
    assert_eq!(
        event["insert_id"],
        json!("5E7B1C2A-1111-4222-8333-444455556666")
    );
    assert_eq!(event["partner_id"], json!("fullrevenue"));
    assert_eq!(event["platform"], json!("iOS"));
    assert_eq!(event["revenue"], json!(10.79));
    assert_eq!(event["price"], json!(10.79));
    assert_eq!(event["quantity"], json!(1));
    assert_eq!(event["productId"], json!("pro_monthly"));
    assert_eq!(event["revenueType"], json!("purchase"));
    assert_eq!(event["country"], json!("DE"));
    assert_eq!(
        event["user_properties"],
        json!({ "$set": { "rc_subscription_status": "active" } })
    );
    assert_eq!(body(&plan)["options"], json!({ "min_id_length": 1 }));
    assert_eq!(
        event["event_properties"],
        json!({
            "app_user_id": "user_42", "original_app_user_id": "$RCAnonymousID:abc",
            "aliases": ["$RCAnonymousID:abc", "user_42"], "product_id": "pro_monthly",
            "period_type": "NORMAL", "purchased_at": "2026-09-21T14:13:20Z",
            "expiration_at": "2026-10-21T14:13:20Z", "environment": "PRODUCTION",
            "store": "APP_STORE", "entitlement_id": null, "entitlement_ids": ["pro"],
            "presented_offering_id": "default", "transaction_id": "2000000111",
            "original_transaction_id": "2000000111", "country_code": "DE", "currency": "EUR",
            "revenue": 10.79, "app_id": "app_ios",
            "subscriber_attributes": purchase()["subscriber_attributes"],
        })
    );
}

#[test]
fn mixpanel_tracks_and_engages() {
    let plan = plan("mixpanel", &purchase());
    let (name, requests) = sent(&plan);
    assert_eq!(name, "rc_initial_purchase_event");
    assert_eq!(
        requests
            .iter()
            .map(|request| request.url.as_str())
            .collect::<Vec<_>>(),
        vec![
            "https://api.mixpanel.com/track?verbose=1",
            "https://api.mixpanel.com/engage?verbose=1",
        ]
    );
    assert_eq!(
        body(&plan),
        json!([{
            "event": "rc_initial_purchase_event",
            "properties": {
                "token": "mp_token", "distinct_id": "user_42", "time": 1_790_000_000i64,
                "$insert_id": "5E7B1C2A-1111-4222-8333-444455556666", "revenue": 10.79,
                "currency": "USD", "product_id": "pro_monthly", "store": "APP_STORE",
                "offer_code": null, "period_type": "NORMAL", "environment": "PRODUCTION",
                "entitlement_ids": ["pro"], "presented_offering_id": "default",
                "transaction_id": "2000000111", "original_transaction_id": "2000000111",
                "app_user_id": "user_42", "original_app_user_id": "$RCAnonymousID:abc",
                "app_id": "app_ios", "$country_code": "DE",
                "price_in_purchased_currency": 9.99, "purchased_currency": "EUR",
            },
        }])
    );
    let engage: Value = serde_json::from_str(&requests[1].body).expect("the engage body");
    assert_eq!(
        engage,
        json!([
            { "$token": "mp_token", "$distinct_id": "user_42", "$ignore_time": true, "$set": { "rc_subscription_status": "active" } },
            { "$token": "mp_token", "$distinct_id": "user_42", "$ignore_time": true, "$append": { "$transactions": { "$time": "2026-09-21T14:13:20", "$amount": 10.79, "product_id": "pro_monthly", "store": "APP_STORE" } } },
        ])
    );
}

#[test]
fn posthog_captures_with_uuid_and_set() {
    let plan = plan("posthog", &purchase());
    let (name, requests) = sent(&plan);
    assert_eq!(name, "rc_initial_purchase_event");
    assert_eq!(requests[0].url, "https://eu.i.posthog.com/i/v0/e/");
    assert_eq!(
        body(&plan),
        json!({
            "api_key": "phc_live",
            "event": "rc_initial_purchase_event",
            "distinct_id": "user_42",
            "timestamp": "2026-09-21T14:13:20.000Z",
            "uuid": "5e7b1c2a-1111-4222-8333-444455556666",
            "properties": {
                "app_user_id": "user_42", "original_app_user_id": "$RCAnonymousID:abc",
                "aliases": ["$RCAnonymousID:abc", "user_42"], "product_id": "pro_monthly",
                "period_type": "NORMAL", "purchased_at": "2026-09-21T14:13:20Z",
                "expiration_at": "2026-10-21T14:13:20Z", "environment": "PRODUCTION",
                "store": "APP_STORE", "entitlement_id": null, "entitlement_ids": ["pro"],
                "presented_offering_id": "default", "transaction_id": "2000000111",
                "original_transaction_id": "2000000111", "country_code": "DE", "currency": "EUR",
                "revenue": 10.79, "app_id": "app_ios",
                "subscriber_attributes": purchase()["subscriber_attributes"],
                "insert_id": "5E7B1C2A-1111-4222-8333-444455556666",
                "platform": "iOS", "rc_subscription_status": "active",
                "$set": { "rc_subscription_status": "active" },
            },
        })
    );
    // A custom host loses its trailing slashes.
    let (settings, secrets) = config("posthog");
    let mut settings = settings;
    settings.insert("region".to_owned(), json!("custom"));
    settings.insert("host".to_owned(), json!("https://ph.example.com/"));
    let names = Map::new();
    let context = context();
    let event = purchase();
    let input = BuildInput {
        kind: "posthog",
        event: &event,
        settings: &settings,
        secrets: &secrets,
        event_names: &names,
        context: &context,
        now: now(),
    };
    let plan = build("posthog", &input);
    assert_eq!(sent(&plan).1[0].url, "https://ph.example.com/i/v0/e/");
}

#[test]
fn firebase_posts_the_measurement_protocol_event() {
    let plan = plan("firebase", &purchase());
    let (name, requests) = sent(&plan);
    assert_eq!(name, "purchase");
    assert_eq!(
        requests[0].url,
        "https://www.google-analytics.com/mp/collect?firebase_app_id=1%3A123%3Aios%3Aabc&api_secret=ga_ios"
    );
    assert_eq!(
        body(&plan),
        json!({
            "app_instance_id": "f1rebase-instance",
            "user_id": "user_42",
            "timestamp_micros": 1_790_000_000_000_000i64,
            "events": [{ "name": "purchase", "params": {
                "event_id": "5E7B1C2A-1111-4222-8333-444455556666",
                "product_id": "pro_monthly", "period_type": "NORMAL",
                "purchased_at": 1_790_000_000_000_000i64,
                "expiration_at": 1_792_592_000_000_000i64,
                "environment": "PRODUCTION", "presented_offering_id": "default",
                "transaction_id": "2000000111", "original_transaction_id": "2000000111",
                "affiliation": "APP_STORE", "original_app_user_id": "$RCAnonymousID:abc",
                "app_id": "app_ios", "currency": "USD", "value": 10.79, "coupon": "",
                "is_trial_conversion": false, "is_renewal": false,
                "items": [{ "item_id": "pro_monthly", "affiliation": "APP_STORE" }],
            } }],
        })
    );
}

#[test]
fn bigquery_inserts_one_row_keyed_by_the_event_id() {
    let plan = plan("bigquery", &purchase());
    let (name, requests) = sent(&plan);
    assert_eq!(name, "INITIAL_PURCHASE");
    assert_eq!(
        requests[0].url,
        "https://bigquery.googleapis.com/bigquery/v2/projects/acme-data/datasets/revenue/tables/fullrevenue_events/insertAll"
    );
    assert_eq!(
        requests[0].headers,
        vec![
            ("content-type".to_owned(), "application/json".to_owned()),
            ("authorization".to_owned(), "Bearer ya29.token".to_owned()),
        ]
    );
    let body = body(&plan);
    assert_eq!(body["kind"], json!("bigquery#tableDataInsertAllRequest"));
    assert_eq!(body["skipInvalidRows"], json!(false));
    assert_eq!(body["ignoreUnknownValues"], json!(true));
    assert_eq!(
        body["rows"][0]["insertId"],
        json!("5E7B1C2A-1111-4222-8333-444455556666")
    );
    let row = &body["rows"][0]["json"];
    assert_eq!(row["id"], json!("5E7B1C2A-1111-4222-8333-444455556666"));
    assert_eq!(row["type"], json!("INITIAL_PURCHASE"));
    assert_eq!(row["event_timestamp"], json!("2026-09-21T14:13:20.000Z"));
    assert_eq!(row["app_user_id"], json!("user_42"));
    assert_eq!(row["original_app_user_id"], json!("$RCAnonymousID:abc"));
    assert_eq!(row["aliases"], json!(["$RCAnonymousID:abc", "user_42"]));
    assert_eq!(row["app_id"], json!("app_ios"));
    assert_eq!(row["environment"], json!("PRODUCTION"));
    assert_eq!(row["store"], json!("APP_STORE"));
    assert_eq!(row["product_id"], json!("pro_monthly"));
    assert_eq!(row["new_product_id"], Value::Null);
    assert_eq!(row["period_type"], json!("NORMAL"));
    assert_eq!(row["purchased_at"], json!("2026-09-21T14:13:20.000Z"));
    assert_eq!(row["expiration_at"], json!("2026-10-21T14:13:20.000Z"));
    assert_eq!(row["entitlement_ids"], json!(["pro"]));
    assert_eq!(row["presented_offering_id"], json!("default"));
    assert_eq!(row["transaction_id"], json!("2000000111"));
    assert_eq!(row["original_transaction_id"], json!("2000000111"));
    assert_eq!(row["country_code"], json!("DE"));
    assert_eq!(row["currency"], json!("EUR"));
    assert_eq!(row["price_in_purchased_currency"], json!(9.99));
    assert_eq!(row["price_usd"], json!(10.79));
    assert_eq!(row["revenue_usd"], json!(10.79));
    assert_eq!(row["is_trial_conversion"], Value::Null);
    assert_eq!(row["cancel_reason"], Value::Null);
    assert_eq!(row["expiration_reason"], Value::Null);
    // `payload` is the whole event, JSON-equal (the member order is `serde_json`'s).
    let payload: Value =
        serde_json::from_str(row["payload"].as_str().expect("a JSON string")).expect("a row");
    assert_eq!(payload, Value::Object(purchase()));
}

#[test]
fn appsflyer_posts_the_mobile_s2s_event() {
    let plan = plan("appsflyer", &purchase());
    let (name, requests) = sent(&plan);
    assert_eq!(name, "rc_initial_purchase_event");
    assert_eq!(
        requests[0].url,
        "https://api2.appsflyer.com/inappevent/id123456789"
    );
    assert_eq!(requests[0].headers[1].1, "af_dev_key");
    let body = body(&plan);
    assert_eq!(body["appsflyer_id"], json!("1700000000000-1234567"));
    assert_eq!(body["customer_user_id"], json!("user_42"));
    assert_eq!(body["eventName"], json!("rc_initial_purchase_event"));
    let value: Value =
        serde_json::from_str(body["eventValue"].as_str().expect("a JSON string")).expect("value");
    assert_eq!(
        value,
        json!({
            "af_revenue": "10.79", "af_price": 10.79, "renewal": "false",
            "af_content_id": "pro_monthly", "af_currency": "USD", "af_order_id": "2000000111",
        })
    );
    assert_eq!(body["eventCurrency"], json!("USD"));
    assert_eq!(body["eventTime"], json!("2026-09-21 14:13:20.000"));
    assert_eq!(body["af_events_api"], json!("true"));
    assert_eq!(body["idfa"], json!("AEBE52E7-03EE-455A-B3C4-E57283966239"));
    assert_eq!(body["idfv"], json!("7B4E1C2A-19F2-4E0B-9C0F-2D4A7B1E9A11"));
    assert_eq!(body["ip"], json!("203.0.113.7"));
    assert_eq!(body["bundleIdentifier"], json!("com.example.scanner"));
}

#[test]
fn adjust_posts_the_form_with_the_steps_token() {
    let plan = plan("adjust", &purchase());
    let (name, requests) = sent(&plan);
    assert_eq!(name, "ev_ip");
    assert_eq!(requests[0].method, "POST");
    assert_eq!(requests[0].url, "https://s2s.adjust.com/event");
    assert_eq!(
        requests[0].headers,
        vec![
            (
                "content-type".to_owned(),
                "application/x-www-form-urlencoded".to_owned()
            ),
            ("authorization".to_owned(), "Bearer adj_oauth".to_owned()),
        ]
    );
    let form: BTreeMap<String, String> = url::form_urlencoded::parse(requests[0].body.as_bytes())
        .into_owned()
        .collect();
    let expected: BTreeMap<String, String> = [
        ("s2s", "1"),
        ("app_token", "ios_app_tok"),
        ("event_token", "ev_ip"),
        ("adid", "adid_9f8e"),
        ("created_at_unix", "1790000000"),
        ("environment", "production"),
        ("idfa", "AEBE52E7-03EE-455A-B3C4-E57283966239"),
        ("idfv", "7B4E1C2A-19F2-4E0B-9C0F-2D4A7B1E9A11"),
        ("ip_address", "203.0.113.7"),
        ("revenue", "10.79"),
        ("currency", "USD"),
        (
            "callback_params",
            "{\"app_id\":\"app_ios\",\"app_user_id\":\"user_42\",\"product_id\":\"pro_monthly\"}",
        ),
    ]
    .into_iter()
    .map(|(key, value)| (key.to_owned(), value.to_owned()))
    .collect();
    assert_eq!(form, expected);
}

#[test]
fn meta_posts_the_conversions_api_event() {
    let plan = plan("meta", &purchase());
    let (name, requests) = sent(&plan);
    assert_eq!(name, "Subscribe");
    assert_eq!(
        requests[0].url,
        "https://graph.facebook.com/v21.0/1234567890/events"
    );
    assert_eq!(
        body(&plan),
        json!({
            "access_token": "EAAB_token",
            "partner_agent": "fullrevenue",
            "data": [{
                "event_name": "Subscribe",
                "event_time": 1_790_000_000i64,
                "event_id": "5E7B1C2A-1111-4222-8333-444455556666",
                "action_source": "app",
                "user_data": {
                    "external_id": ["573baabb5ca42a23f3a118d027eadd8dc9bed70e40708a1b1ed9410b00feed0e"],
                    "madid": "AEBE52E7-03EE-455A-B3C4-E57283966239",
                    "anon_id": "XZ1A2B3C",
                    "em": ["4be15ac83ae8c671231bdfc73fb0ee64f45e57cbbb1af848ea24cf6d0c24b65b"],
                    "ph": ["90be998a6e4b5bec4f18e14bc56a618ba6dd57100b89276067e3a77ff7140b4a"],
                    "client_ip_address": "203.0.113.7",
                },
                "custom_data": {
                    "currency": "USD", "value": 10.79, "order_id": "2000000111",
                    "content_type": "product", "content_ids": ["pro_monthly"],
                    "contents": [{ "id": "pro_monthly", "quantity": 1 }],
                },
                "app_data": {
                    "advertiser_tracking_enabled": 1,
                    "application_tracking_enabled": 1,
                    "vendor_id": "7B4E1C2A-19F2-4E0B-9C0F-2D4A7B1E9A11",
                    "extinfo": ["i2", "com.example.scanner", "", "3.4.1", "18.5", "", "en_US", "", "", 0, 0, "", 0, 0, 0, ""],
                },
            }],
        })
    );
    // Meta reads the device's address from X-Forwarded-For.
    assert_eq!(
        requests[0].headers[1],
        ("x-forwarded-for".to_owned(), "203.0.113.7".to_owned())
    );
}

#[test]
fn the_webhook_adapter_posts_the_stored_body() {
    let plan = plan("appstack", &purchase());
    let (name, requests) = sent(&plan);
    assert_eq!(name, "INITIAL_PURCHASE");
    assert_eq!(requests[0].method, "POST");
    assert_eq!(requests[0].url, "https://api.event.appstack.tech/x");
    assert_eq!(
        requests[0].headers,
        vec![
            ("content-type".to_owned(), "application/json".to_owned()),
            (
                "authorization".to_owned(),
                "Bearer appstack-token".to_owned()
            ),
        ]
    );
    assert_eq!(
        body(&plan),
        json!({ "api_version": "1.0", "event": Value::Object(purchase()) })
    );
}

// ---- Every partner builds ---------------------------------------------------------------------

#[test]
fn every_catalogue_entry_has_a_builder() {
    let event = purchase_with_ids();
    let connections = ["admob", "apple_search_ads", "intercom_inbox", "zendesk"];
    let kinds: Vec<&str> = [
        "slack",
        "segment",
        "amplitude",
        "mixpanel",
        "posthog",
        "firebase",
        "bigquery",
        "appsflyer",
        "adjust",
        "meta",
        "mparticle",
        "statsig",
        "superwall",
        "telemetrydeck",
        "appstack",
        "asapty",
        "branch",
        "google_tag_manager",
        "kochava",
        "airbridge",
        "splitmetrics",
        "singular",
        "solarengine",
        "tenjin",
        "airship",
        "braze",
        "clevertap",
        "customerio",
        "discord",
        "intercom",
        "iterable",
        "onesignal",
        "admob",
        "apple_search_ads",
        "intercom_inbox",
        "zendesk",
    ]
    .to_vec();
    assert_eq!(
        kinds.len(),
        36,
        "32 partners that send events and 4 connections"
    );
    for kind in kinds {
        let plan = plan(kind, &event);
        if connections.contains(&kind) {
            assert_eq!(
                skip_reason(&plan),
                "This connection sends no events.",
                "{kind}"
            );
            continue;
        }
        let (name, requests) = sent(&plan);
        assert!(!name.is_empty(), "{kind} has a name");
        assert!(!requests.is_empty(), "{kind} sends a request");
        for request in requests {
            assert!(
                request.url.starts_with("https://") || request.url.starts_with("http://"),
                "{kind} URL {}",
                request.url
            );
            assert!(
                ["POST", "PUT", "PATCH", "GET"].contains(&request.method),
                "{kind} method {}",
                request.method
            );
        }
    }
}

#[test]
fn every_partner_sends_the_purchase_and_skips_what_it_does_not_take() {
    for kind in [
        "slack",
        "segment",
        "amplitude",
        "mixpanel",
        "posthog",
        "firebase",
        "bigquery",
        "appsflyer",
        "adjust",
        "meta",
        "mparticle",
        "statsig",
        "superwall",
        "telemetrydeck",
        "appstack",
        "asapty",
        "branch",
        "google_tag_manager",
        "kochava",
        "airbridge",
        "splitmetrics",
        "singular",
        "solarengine",
        "tenjin",
        "airship",
        "braze",
        "clevertap",
        "customerio",
        "discord",
        "intercom",
        "iterable",
        "onesignal",
    ] {
        assert!(
            catalog::sends_event(kind, &purchase()),
            "{kind} sends INITIAL_PURCHASE"
        );
        let mut subscription_paused = purchase();
        subscription_paused.insert("type".to_owned(), json!("SUBSCRIPTION_PAUSED"));
        if !catalog::sends_event(kind, &subscription_paused) {
            assert!(
                matches!(plan(kind, &subscription_paused), Plan::Skip(_)),
                "{kind} skips SUBSCRIPTION_PAUSED"
            );
        }
    }
    for kind in ["admob", "apple_search_ads", "intercom_inbox", "zendesk"] {
        assert!(
            !catalog::sends_event(kind, &purchase()),
            "{kind} sends nothing"
        );
    }
    assert!(!catalog::sends_event("nope", &purchase()));
}

// ---- The filters and skip rules --------------------------------------------------------------

#[test]
fn the_event_filters_match_the_typescript() {
    let expiration = {
        let mut event = purchase();
        event.insert("type".to_owned(), json!("EXPIRATION"));
        event
    };
    let cancellation = {
        let mut event = purchase();
        event.insert("type".to_owned(), json!("CANCELLATION"));
        event.insert("cancel_reason".to_owned(), json!("CUSTOMER_SUPPORT"));
        event
    };
    let transfer = {
        let mut event = purchase();
        event.insert("type".to_owned(), json!("TRANSFER"));
        event
    };
    let extended = {
        let mut event = purchase();
        event.insert("type".to_owned(), json!("SUBSCRIPTION_EXTENDED"));
        event
    };
    assert!(!catalog::sends_event("slack", &expiration));
    assert!(catalog::sends_event("slack", &cancellation));
    assert!(!catalog::sends_event("meta", &cancellation));
    assert!(catalog::sends_event("bigquery", &extended));
    assert!(!catalog::sends_event("amplitude", &transfer));
    assert!(catalog::sends_event("firebase", &transfer));
    assert!(catalog::sends_event("appstack", &transfer));
    assert!(!catalog::sends_event("appstack", &extended));
    assert!(!catalog::sends_event("asapty", &{
        let mut test = purchase();
        test.insert("type".to_owned(), json!("TEST"));
        test
    }));
}

#[test]
fn sandbox_events_need_the_sandbox_keys() {
    let mut sandbox = purchase();
    sandbox.insert("environment".to_owned(), json!("SANDBOX"));
    assert_eq!(
        skip_reason(&plan("mixpanel", &sandbox)),
        "Sandbox events need a sandbox project token."
    );
    assert_eq!(
        skip_reason(&plan("posthog", &sandbox)),
        "Sandbox events need a sandbox project API key."
    );
    assert_eq!(
        skip_reason(&plan("appsflyer", &sandbox)),
        "Sandbox events need a sandbox developer key."
    );
    assert_eq!(
        skip_reason(&plan("meta", &sandbox)),
        "Sandbox events need a sandbox dataset ID and access token."
    );
    let amplitude = plan("amplitude", &sandbox);
    assert_eq!(body(&amplitude)["api_key"], json!("amp_sandbox"));
    let adjust = plan("adjust", &sandbox);
    let Plan::Send { requests, .. } = &adjust else {
        panic!("adjust sends sandbox events")
    };
    let form: BTreeMap<String, String> = url::form_urlencoded::parse(requests[0].body.as_bytes())
        .into_owned()
        .collect();
    assert_eq!(form.get("environment").map(String::as_str), Some("sandbox"));
}

#[test]
fn attribution_partners_need_their_device_ids() {
    let mut bare = purchase();
    bare.insert("subscriber_attributes".to_owned(), json!({}));
    assert!(skip_reason(&plan("appsflyer", &bare)).contains("$appsflyerId"));
    assert!(skip_reason(&plan("adjust", &bare)).contains("$adjustId"));
    assert!(skip_reason(&plan("meta", &bare)).contains("$fbAnonId"));
    assert!(skip_reason(&plan("firebase", &bare)).contains("$firebaseAppInstanceId"));
    let adjust_issue = {
        let mut event = purchase();
        event.insert("type".to_owned(), json!("BILLING_ISSUE"));
        event
    };
    assert_eq!(
        skip_reason(&plan("adjust", &adjust_issue)),
        "BILLING_ISSUE events are not sent to Adjust."
    );
    // An event with no token configured is skipped with the step's name.
    let (mut settings, secrets) = config("adjust");
    settings.insert("event_tokens".to_owned(), json!({}));
    let names = Map::new();
    let context = context();
    let event = purchase();
    let adjust_plan = build(
        "adjust",
        &BuildInput {
            kind: "adjust",
            event: &event,
            settings: &settings,
            secrets: &secrets,
            event_names: &names,
            context: &context,
            now: now(),
        },
    );
    assert_eq!(
        skip_reason(&adjust_plan),
        "No Adjust event token is set for initial_purchase."
    );
    // A denied ATT consent blocks Meta unless the setting overrides it.
    let denied = {
        let mut event = purchase();
        event.insert(
            "subscriber_attributes".to_owned(),
            json!({ "$fbAnonId": { "value": "XZ1A2B3C", "updated_at_ms": 1i64 },
                    "$attConsentStatus": { "value": "denied", "updated_at_ms": 1i64 } }),
        );
        event
    };
    assert!(skip_reason(&plan("meta", &denied)).contains("ATT"));
}

#[test]
fn refunds_are_not_sent_to_meta_and_tests_need_a_code() {
    let refund = {
        let mut event = purchase();
        event.insert("type".to_owned(), json!("CANCELLATION"));
        event.insert("cancel_reason".to_owned(), json!("CUSTOMER_SUPPORT"));
        event
    };
    assert_eq!(
        skip_reason(&plan("meta", &refund)),
        "CANCELLATION events are not sent to Meta."
    );
    let test = {
        let mut event = purchase();
        event.insert("type".to_owned(), json!("TEST"));
        event
    };
    assert!(skip_reason(&plan("meta", &test)).contains("test event code"));
}

#[test]
fn analytics_partners_name_the_steps_and_take_overrides() {
    for kind in ["segment", "amplitude", "mixpanel", "posthog"] {
        assert_eq!(
            sent(&plan(kind, &purchase())).0,
            "rc_initial_purchase_event"
        );
        let mut trial = purchase();
        trial.insert("period_type".to_owned(), json!("TRIAL"));
        assert_eq!(sent(&plan(kind, &trial)).0, "rc_trial_started_event");
        let mut cancelled_trial = purchase();
        cancelled_trial.insert("type".to_owned(), json!("CANCELLATION"));
        cancelled_trial.insert("period_type".to_owned(), json!("TRIAL"));
        assert_eq!(
            sent(&plan(kind, &cancelled_trial)).0,
            "rc_trial_cancelled_event"
        );
        let (settings, secrets) = config(kind);
        let names: Map<String, Value> = [("initial_purchase".to_owned(), json!("Subscribed"))]
            .into_iter()
            .collect();
        let context = context();
        let event = purchase();
        let overridden_plan = build(
            kind,
            &BuildInput {
                kind,
                event: &event,
                settings: &settings,
                secrets: &secrets,
                event_names: &names,
                context: &context,
                now: now(),
            },
        );
        assert_eq!(sent(&overridden_plan).0, "Subscribed");
    }
}

#[test]
fn partner_answers_that_mean_rejected() {
    assert!(
        catalog::response_error("mixpanel", 200, r#"{"status":0,"error":"token invalid"}"#)
            .expect("rejected")
            .contains("token invalid")
    );
    assert_eq!(
        catalog::response_error("mixpanel", 200, r#"{"status":1,"error":null}"#),
        None
    );
    assert!(
        catalog::response_error(
            "bigquery",
            200,
            r#"{"insertErrors":[{"index":0,"errors":[{"reason":"invalid"}]}]}"#
        )
        .expect("rejected")
        .contains("invalid")
    );
    assert_eq!(catalog::response_error("slack", 200, "ok"), None);
    assert!(
        catalog::response_error("slack", 200, "no_service")
            .expect("rejected")
            .contains("no_service")
    );
    assert_eq!(catalog::response_error("firebase", 204, ""), None);
    assert!(
        catalog::response_error("amplitude", 400, r#"{"error":"missing api_key"}"#)
            .expect("rejected")
            .contains("HTTP 400")
    );
    for (kind, body, expected) in [
        ("statsig", r#"{"success":false}"#, "Statsig"),
        ("asapty", r#"{"result":{"status":"ERROR"}}"#, "Asapty"),
        ("branch", r#"{"error":{"message":"bad"}}"#, "Branch"),
        ("kochava", r#"{"success":"0"}"#, "Kochava"),
        (
            "singular",
            r#"{"status":"error","reason":"no id"}"#,
            "Singular",
        ),
        ("tenjin", r#"{"code":400}"#, "Tenjin"),
        ("airbridge", r#"{"error":"bad"}"#, "Airbridge"),
        ("airship", r#"{"ok":false,"error":"bad"}"#, "Airship"),
        ("braze", r#"{"message":"nope"}"#, "Braze"),
        (
            "clevertap",
            r#"{"status":"fail","error":"bad"}"#,
            "CleverTap",
        ),
        (
            "intercom",
            r#"{"type":"error.list","errors":[{"message":"bad"}]}"#,
            "Intercom",
        ),
        ("iterable", r#"{"code":"Fail","msg":"bad"}"#, "Iterable"),
        ("onesignal", r#"{"errors":[{"title":"bad"}]}"#, "OneSignal"),
    ] {
        let error = catalog::response_error(kind, 200, body).expect(kind);
        assert!(error.contains(expected), "{kind}: {error}");
    }
    for (kind, body) in [
        ("statsig", r#"{"success":true}"#),
        ("asapty", r#"{"result":{"status":"OK"}}"#),
        ("kochava", r#"{"success":"1"}"#),
        ("singular", r#"{"status":"ok"}"#),
        ("tenjin", r#"{"code":200}"#),
        ("braze", r#"{"message":"success"}"#),
        ("clevertap", r#"{"status":"success"}"#),
        ("iterable", r#"{"code":"Success"}"#),
    ] {
        assert_eq!(catalog::response_error(kind, 200, body), None, "{kind}");
    }
    for status in [None, Some(408), Some(429), Some(500), Some(503)] {
        assert!(catalog::retryable_status(status), "{status:?}");
    }
    for status in [Some(400), Some(401), Some(403), Some(404)] {
        assert!(!catalog::retryable_status(status), "{status:?}");
    }
}

#[test]
fn the_ports_default_names_match_the_typescript() {
    use super::common::Concept;
    assert_eq!(
        catalog::default_name("meta", Concept::TrialStarted).as_deref(),
        Some("StartTrial")
    );
    assert_eq!(
        catalog::default_name("firebase", Concept::InitialPurchase).as_deref(),
        Some("purchase")
    );
    assert_eq!(
        catalog::default_name("mparticle", Concept::NonSubscriptionPurchase).as_deref(),
        Some("non_renewing_purchase")
    );
    assert_eq!(
        catalog::default_name("asapty", Concept::NonSubscriptionPurchase).as_deref(),
        Some("non_renewing_purchase_event")
    );
    assert_eq!(
        catalog::default_name("branch", Concept::TrialStarted).as_deref(),
        Some("START_TRIAL")
    );
    assert_eq!(
        catalog::default_name("kochava", Concept::NonSubscriptionPurchase).as_deref(),
        Some("Purchase")
    );
    assert_eq!(
        catalog::default_name("airbridge", Concept::Cancellation).as_deref(),
        Some("airbridge.unsubscribe")
    );
    assert_eq!(
        catalog::default_name("google_tag_manager", Concept::FunnelViewed).as_deref(),
        Some("page_view")
    );
    assert_eq!(
        catalog::default_name("tenjin", Concept::Renewal),
        None,
        "a purchase step takes no event name"
    );
    assert_eq!(catalog::default_name("slack", Concept::Renewal), None);
    assert_eq!(
        catalog::default_name("telemetrydeck", Concept::Renewal).as_deref(),
        Some("rc_renewal_event")
    );
    assert_eq!(catalog::default_name("bigquery", Concept::Renewal), None);
    assert_eq!(catalog::default_name("adjust", Concept::Renewal), None);
    assert_eq!(
        catalog::default_name("segment", Concept::PurchaseRedeemed).as_deref(),
        Some("rc_purchase_redeemed")
    );
    assert_eq!(
        catalog::default_name("segment", Concept::FunnelViewed).as_deref(),
        Some("fr_funnel_viewed")
    );
    assert_eq!(
        catalog::default_name("segment", Concept::PaywallImpression).as_deref(),
        Some("paywall_impression")
    );
}
