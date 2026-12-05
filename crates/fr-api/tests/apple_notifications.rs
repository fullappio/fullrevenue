//! `POST /v1/notifications/apple/{app_id}` (App Store Server Notifications V2) against a real
//! database.
//!
//! It opens a temp SQLite file with the generated schema, seeds [`SEED`] (one project, the App
//! Store apps, two chains and a customer named by an `appAccountToken`), generates a throwaway
//! P-256 chain shaped like Apple's and posts signed notifications through the axum router with
//! `tower::ServiceExt::oneshot`.
//!
//! What it proves, case by case against `apps/server/test/apple-notifications.test.ts`:
//! - `TEST` is acknowledged, moves `apps.last_notification_at` and records no event;
//! - `DID_RENEW` stores the raw body, type/subtype/environment, applies the new period through the
//!   receipt pipeline (subscriptions, transactions, events) and the customer info returns the new
//!   expiry;
//! - replaying the same `notificationUUID` is acknowledged without a second row, event or
//!   transaction; an older period never rolls the chain back;
//! - a row left failed is processed again (Apple's retry after a 500);
//! - auto-renew off/on are CANCELLATION/UNCANCELLATION;
//! - `DID_FAIL_TO_RENEW`/`GRACE_PERIOD` writes the billing issue, the grace end and
//!   CANCELLATION(BILLING_ERROR); `REFUND`/`REFUND_REVERSED` move access and the ledger;
//! - an unknown purchase is acknowledged and creates nothing unless `track_new_purchases` is on,
//!   an `appAccountToken` attaches the purchase to that customer, `ONE_TIME_CHARGE` records a
//!   non-renewing purchase;
//! - an Xcode (`LocalTesting`) payload verifies against `credentials.xcode_certificate`;
//! - an untrusted chain, bad JSON, a missing payload, a broken JWS, an expired certificate and
//!   another bundle id are 400 rejected requests stored with `rejected = true`, and an unknown or
//!   non-App-Store app is 404;
//! - rejected requests are capped at 30 per (app, IP /64) per window (31st is 429), while another
//!   address still gets its 400.

use std::sync::atomic::{AtomicU64, Ordering};

use axum::Router;
use axum::body::Body;
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use chrono::{DateTime, Utc};
use http::{HeaderMap, Method, Request, StatusCode, header};
use p256::ecdsa::SigningKey;
use p256::ecdsa::signature::Signer;
use p256::pkcs8::DecodePrivateKey;
use rcgen::{BasicConstraints, CertificateParams, CustomExtension, DnType, IsCa, Issuer, KeyPair};
use serde_json::{Value, json};
use tower::ServiceExt;

mod forward_common;
use forward_common::{FakeForward, set_forward_url};

use fr_api::AppState;
use fr_db::Client;
use fr_db::Executor;

use fr_test_support::{TestDb as TestDatabase, connect_ready};

/// 2026-09-01T12:00:00Z, the first purchase in every fixture.
const T0: i64 = 1_788_264_000_000;
/// One day in milliseconds.
const DAY: i64 = 86_400_000;
/// The seed's project and bundle.
const PROJECT: &str = "proj_ntf";
const BUNDLE: &str = "com.example.scanner";

/// The seed, also applied by hand to compare against the TypeScript server.
const SEED: &str = include_str!("sqlite/apple_notifications_seed.sql");

fn ms(value: i64) -> DateTime<Utc> {
    DateTime::from_timestamp_millis(value).expect("a valid timestamp")
}

// ---- A throwaway PKI shaped like Apple's -------------------------------------------------------

const OID_APPLE_LEAF: &[u64] = &[1, 2, 840, 113_635, 100, 6, 11, 1];
const OID_APPLE_INTERMEDIATE: &[u64] = &[1, 2, 840, 113_635, 100, 6, 2, 1];

/// A test signing chain: leaf, intermediate and root, with Apple's marker OIDs.
struct Pki {
    root_der: Vec<u8>,
    x5c: Vec<String>,
    signer: SigningKey,
}

fn key() -> (KeyPair, SigningKey) {
    let key = KeyPair::generate().expect("generate a P-256 key");
    let secret =
        p256::SecretKey::from_pkcs8_der(&key.serialize_der()).expect("rcgen key is PKCS#8");
    (key, SigningKey::from(secret))
}

fn params(common_name: &str, ca: bool, oids: &[&[u64]]) -> CertificateParams {
    let mut params = CertificateParams::new(Vec::<String>::new()).expect("certificate params");
    params
        .distinguished_name
        .push(DnType::CommonName, common_name);
    params.is_ca = if ca {
        IsCa::Ca(BasicConstraints::Unconstrained)
    } else {
        IsCa::ExplicitNoCa
    };
    params.not_before = rcgen::date_time_ymd(2020, 1, 1);
    params.not_after = rcgen::date_time_ymd(2040, 1, 1);
    for oid in oids {
        params
            .custom_extensions
            .push(CustomExtension::from_oid_content(oid, vec![0x05, 0x00]));
    }
    params
}

fn make_pki() -> Pki {
    let (root_key, _) = key();
    let (intermediate_key, _) = key();
    let (leaf_key, leaf_signer) = key();

    let root_params = params("Test Root CA", true, &[]);
    let root_cert = root_params
        .self_signed(&root_key)
        .expect("self-sign the root");
    let root_issuer = Issuer::from_params(&root_params, &root_key);
    let intermediate_params = params("Test WWDR CA", true, &[OID_APPLE_INTERMEDIATE]);
    let intermediate_cert = intermediate_params
        .signed_by(&intermediate_key, &root_issuer)
        .expect("sign the intermediate");
    let intermediate_issuer = Issuer::from_params(&intermediate_params, &intermediate_key);
    let leaf_params = params("Test App Store Signing", false, &[OID_APPLE_LEAF]);
    let leaf_cert = leaf_params
        .signed_by(&leaf_key, &intermediate_issuer)
        .expect("sign the leaf");

    Pki {
        root_der: root_cert.der().to_vec(),
        x5c: [
            leaf_cert.der().to_vec(),
            intermediate_cert.der().to_vec(),
            root_cert.der().to_vec(),
        ]
        .iter()
        .map(|der| STANDARD.encode(der))
        .collect(),
        signer: leaf_signer,
    }
}

fn pem(der: &[u8]) -> String {
    format!(
        "-----BEGIN CERTIFICATE-----\n{}\n-----END CERTIFICATE-----",
        STANDARD.encode(der)
    )
}

fn sign_jws(payload: &Value, pki: &Pki) -> String {
    let header = json!({ "alg": "ES256", "x5c": pki.x5c });
    let header = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&header).expect("header"));
    let payload = URL_SAFE_NO_PAD.encode(serde_json::to_vec(payload).expect("payload"));
    let signing_input = format!("{header}.{payload}");
    let signature: p256::ecdsa::Signature = pki.signer.sign(signing_input.as_bytes());
    format!(
        "{signing_input}.{}",
        URL_SAFE_NO_PAD.encode(signature.to_bytes())
    )
}

/// A fresh `notificationUUID` per payload, so different notifications are different rows.
fn next_uuid() -> String {
    static SEQ: AtomicU64 = AtomicU64::new(1);
    format!(
        "6c4f6a9e-0000-4000-8000-{:012x}",
        SEQ.fetch_add(1, Ordering::Relaxed)
    )
}

/// The `{ signedPayload }` body of a notification, like `notificationBody()` in the TS fixtures.
fn notification_body(
    pki: &Pki,
    notification_type: &str,
    subtype: Option<&str>,
    transaction: Option<&Value>,
    renewal: Option<&Value>,
    over: Value,
) -> String {
    let bundle = transaction
        .and_then(|transaction| transaction.get("bundleId"))
        .and_then(Value::as_str)
        .unwrap_or(BUNDLE);
    let mut data = json!({
        "bundleId": bundle,
        "environment": transaction
            .and_then(|transaction| transaction.get("environment"))
            .and_then(Value::as_str)
            .unwrap_or("Production"),
        "appAppleId": 1_234_567_890i64,
    });
    if let Some(transaction) = transaction {
        data["signedTransactionInfo"] = json!(sign_jws(transaction, pki));
    }
    if let Some(renewal) = renewal {
        data["signedRenewalInfo"] = json!(sign_jws(renewal, pki));
    }
    let mut payload = json!({
        "notificationType": notification_type,
        "notificationUUID": next_uuid(),
        "version": "2.0",
        "signedDate": transaction
            .and_then(|transaction| transaction.get("signedDate"))
            .and_then(Value::as_i64)
            .unwrap_or(T0) + 1000,
        "data": data,
    });
    if let Some(subtype) = subtype {
        payload["subtype"] = json!(subtype);
    }
    merge(&mut payload, &over);
    format!("{{\"signedPayload\":\"{}\"}}", sign_jws(&payload, pki))
}

fn transaction(over: Value) -> Value {
    let transaction_id = over
        .get("transactionId")
        .and_then(Value::as_str)
        .unwrap_or("2000000001");
    let mut payload = json!({
        "transactionId": transaction_id,
        "originalTransactionId": transaction_id,
        "bundleId": BUNDLE,
        "productId": "pro_monthly",
        "purchaseDate": T0,
        "originalPurchaseDate": T0,
        "expiresDate": T0 + 30 * DAY,
        "type": "Auto-Renewable Subscription",
        "inAppOwnershipType": "PURCHASED",
        "environment": "Production",
        "storefront": "USA",
        "price": 9990,
        "currency": "USD",
        "signedDate": T0,
    });
    merge(&mut payload, &over);
    payload
}

fn renewal(over: Value) -> Value {
    let mut payload = json!({
        "originalTransactionId": "2000000001",
        "productId": "pro_monthly",
        "autoRenewProductId": "pro_monthly",
        "autoRenewStatus": 1,
        "signedDate": T0,
    });
    merge(&mut payload, &over);
    payload
}

fn merge(base: &mut Value, over: &Value) {
    let (Some(base), Some(over)) = (base.as_object_mut(), over.as_object()) else {
        return;
    };
    for (key, value) in over {
        if value.is_null() {
            base.remove(key);
        } else {
            base.insert(key.clone(), value.clone());
        }
    }
}

// ---- Requests ----------------------------------------------------------------------------------

fn router(url: &str, now: DateTime<Utc>, roots: Option<Vec<Vec<u8>>>) -> Router {
    let mut state = AppState::with_clock(url, now);
    if let Some(roots) = roots {
        state = state.with_apple_test_roots(roots);
    }
    fr_api::router_with_state(state)
}

async fn post(
    router: &Router,
    path: &str,
    headers: &[(&str, &str)],
    body: &str,
) -> (StatusCode, HeaderMap, Value) {
    let mut request = Request::builder().method(Method::POST).uri(path);
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    let mut response = router
        .clone()
        .oneshot(
            request
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(body.to_owned()))
                .unwrap(),
        )
        .await
        .unwrap();
    // The forwards queued for after the answer (`waitUntil` in the TypeScript).
    for job in fr_api::take_deferred(&mut response) {
        job.await;
    }
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
        .await
        .unwrap();
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).expect("JSON body")
    };
    (status, headers, body)
}

async fn notify(router: &Router, body: &str) -> (StatusCode, Value) {
    let (status, _, body) = post(router, "/v1/notifications/apple/app_ios", &[], body).await;
    (status, body)
}

async fn notify_app(router: &Router, app: &str, body: &str) -> (StatusCode, Value) {
    let (status, _, body) =
        post(router, &format!("/v1/notifications/apple/{app}"), &[], body).await;
    (status, body)
}

async fn get(router: &Router, path: &str, headers: &[(&str, &str)]) -> (StatusCode, Value) {
    let mut request = Request::builder().method(Method::GET).uri(path);
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    let response = router
        .clone()
        .oneshot(request.body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
        .await
        .unwrap();
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).expect("JSON body")
    };
    (status, body)
}

async fn notification_count(client: &Client, app: &str, rejected: bool) -> i64 {
    client
        .query_one(
            "select count(*) from store_notifications where app_id = $1 and rejected = $2",
            &[&app, &rejected],
        )
        .await
        .expect("count notifications")
        .get(0)
}

async fn last_notification(client: &Client, app: &str) -> Option<DateTime<Utc>> {
    client
        .query_one(
            "select last_notification_at from apps where id = $1",
            &[&app],
        )
        .await
        .expect("last_notification_at")
        .get(0)
}

/// `payload -> 'event'` for every event of a customer, in insertion order.
async fn events_of(client: &Client, customer: &str) -> Vec<Value> {
    client
        .query(
            "select payload -> 'event' as event from events \
             where project_id = $1 and customer_id = $2 order by event_timestamp_ms, id",
            &[&PROJECT, &customer],
        )
        .await
        .expect("events")
        .iter()
        .map(|row| row.get::<_, Value>("event"))
        .collect()
}

async fn event_types(client: &Client, customer: &str) -> Vec<String> {
    let mut types: Vec<String> = events_of(client, customer)
        .await
        .iter()
        .filter_map(|event| event.get("type").and_then(Value::as_str).map(str::to_owned))
        .collect();
    types.sort();
    types
}

async fn transaction_count(client: &Client, customer: &str) -> i64 {
    client
        .query_one(
            "select count(*) from transactions where project_id = $1 and customer_id = $2",
            &[&PROJECT, &customer],
        )
        .await
        .expect("transactions")
        .get(0)
}

fn iso(value: DateTime<Utc>) -> String {
    value.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn apple_notifications_follow_the_typescript_route() {
    let database = TestDatabase::start("").await;
    let url = database.url();
    let client = connect_ready(&url).await;
    client
        .batch_execute(SEED)
        .await
        .expect("apply the notification seed");
    drop(client);

    let pki = make_pki();
    let roots = vec![pki.root_der.clone()];
    // `setAppleRootsForTesting([pki.rootPem])`: the router trusts only our throwaway CA.
    let at_t0 = router(&url, ms(T0), Some(roots.clone()));
    let client = connect_ready(&url).await;

    // 1. TEST: acknowledged, last received moves, no event.
    let body = notification_body(&pki, "TEST", None, None, None, json!({}));
    let (status, answer) = notify(&at_t0, &body).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer, json!({ "ok": true }));
    assert_eq!(last_notification(&client, "app_ios").await, Some(ms(T0)));
    assert!(events_of(&client, "cus_user1").await.is_empty());
    let row = client
        .query_one(
            "select type, subtype, environment, error, rejected, processed_at, body \
             from store_notifications where app_id = 'app_ios' limit 1",
            &[],
        )
        .await
        .expect("the TEST row");
    assert_eq!(row.get::<_, String>("type"), "TEST");
    assert_eq!(row.get::<_, Option<String>>("subtype"), None);
    assert_eq!(
        row.get::<_, Option<String>>("environment").as_deref(),
        Some("production")
    );
    assert_eq!(row.get::<_, Option<String>>("error"), None);
    assert!(!row.get::<_, bool>("rejected"));
    assert_eq!(
        row.get::<_, Option<DateTime<Utc>>>("processed_at"),
        Some(ms(T0))
    );
    assert_eq!(row.get::<_, String>("body"), body);

    // 2. DID_RENEW: the raw body is kept, the period moves, RENEWAL and its ledger row appear.
    let renewed = transaction(json!({
        "transactionId": "2000000002",
        "originalTransactionId": "2000000001",
        "purchaseDate": T0 + 30 * DAY,
        "expiresDate": T0 + 60 * DAY,
        "signedDate": T0 + 30 * DAY,
    }));
    let renew_body = notification_body(
        &pki,
        "DID_RENEW",
        None,
        Some(&renewed),
        Some(&renewal(json!({ "signedDate": T0 + 30 * DAY }))),
        json!({}),
    );
    let at_renewal = router(&url, ms(T0 + 30 * DAY), Some(roots.clone()));
    let before = notification_count(&client, "app_ios", false).await;
    let (status, answer) = notify(&at_renewal, &renew_body).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer, json!({ "ok": true }));
    assert_eq!(
        notification_count(&client, "app_ios", false).await,
        before + 1
    );
    let row = client
        .query_one(
            "select type, subtype, environment, error, processed_at, body \
             from store_notifications where app_id = 'app_ios' order by created_at desc, id desc limit 1",
            &[],
        )
        .await
        .expect("the DID_RENEW row");
    assert_eq!(row.get::<_, String>("type"), "DID_RENEW");
    assert_eq!(row.get::<_, Option<String>>("subtype"), None);
    assert_eq!(
        row.get::<_, Option<String>>("environment").as_deref(),
        Some("production")
    );
    assert_eq!(row.get::<_, Option<String>>("error"), None);
    assert_eq!(
        row.get::<_, Option<DateTime<Utc>>>("processed_at"),
        Some(ms(T0 + 30 * DAY))
    );
    assert_eq!(row.get::<_, String>("body"), renew_body);
    assert_eq!(
        last_notification(&client, "app_ios").await,
        Some(ms(T0 + 30 * DAY))
    );

    let subscription = client
        .query_one(
            "select store_transaction_id, purchase_date, expires_date, price_amount, \
             price_currency, price_usd, country_code from subscriptions \
             where project_id = $1 and store = 'app_store' and store_key = '2000000001'",
            &[&PROJECT],
        )
        .await
        .expect("the renewed subscription");
    assert_eq!(
        subscription.get::<_, Option<String>>("store_transaction_id"),
        Some("2000000002".to_owned())
    );
    assert_eq!(
        subscription.get::<_, DateTime<Utc>>("purchase_date"),
        ms(T0 + 30 * DAY)
    );
    assert_eq!(
        subscription.get::<_, Option<DateTime<Utc>>>("expires_date"),
        Some(ms(T0 + 60 * DAY))
    );
    assert_eq!(
        subscription.get::<_, Option<f64>>("price_amount"),
        Some(9.99)
    );
    assert_eq!(
        subscription
            .get::<_, Option<String>>("price_currency")
            .as_deref(),
        Some("USD")
    );
    assert_eq!(subscription.get::<_, Option<f64>>("price_usd"), Some(9.99));
    assert_eq!(
        subscription
            .get::<_, Option<String>>("country_code")
            .as_deref(),
        Some("US")
    );

    let events = events_of(&client, "cus_user1").await;
    assert_eq!(events.len(), 1, "{events:?}");
    assert_eq!(events[0]["type"], "RENEWAL");
    assert_eq!(events[0]["transaction_id"], "2000000002");
    assert_eq!(events[0]["original_transaction_id"], "2000000001");
    assert_eq!(events[0]["price_in_purchased_currency"], json!(9.99));
    assert_eq!(events[0]["store"], "APP_STORE");
    assert_eq!(events[0]["environment"], "PRODUCTION");
    let transactions = client
        .query(
            "select kind, revenue_usd, store_transaction_id from transactions \
             where project_id = $1 and customer_id = 'cus_user1'",
            &[&PROJECT],
        )
        .await
        .expect("the renewal ledger row");
    assert_eq!(transactions.len(), 1);
    assert_eq!(transactions[0].get::<_, String>("kind"), "renewal");
    assert_eq!(transactions[0].get::<_, f64>("revenue_usd"), 9.99);
    assert_eq!(
        transactions[0].get::<_, String>("store_transaction_id"),
        "2000000002"
    );

    // The SDK's customer info sees the new expiry and the entitlement.
    let (status, info) = get(
        &at_renewal,
        "/v1/subscribers/user1",
        &[("authorization", "Bearer appl_ntf_key")],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{info}");
    assert_eq!(
        info["subscriber"]["subscriptions"]["pro_monthly"]["expires_date"],
        json!(iso(ms(T0 + 60 * DAY)))
    );
    assert_eq!(
        info["subscriber"]["entitlements"]["pro"]["expires_date"],
        json!(iso(ms(T0 + 60 * DAY)))
    );

    // 3. The same notification UUID again: acknowledged, no second row, event or transaction.
    let rows = notification_count(&client, "app_ios", false).await;
    let events = events_of(&client, "cus_user1").await;
    let transactions = transaction_count(&client, "cus_user1").await;
    let last = last_notification(&client, "app_ios").await;
    let (status, answer) = notify(&at_renewal, &renew_body).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer, json!({ "ok": true }));
    assert_eq!(notification_count(&client, "app_ios", false).await, rows);
    assert_eq!(events_of(&client, "cus_user1").await, events);
    assert_eq!(transaction_count(&client, "cus_user1").await, transactions);
    assert_eq!(last_notification(&client, "app_ios").await, last);

    // 4. An older period (the first transaction after the renewal) records nothing new.
    let old_body = notification_body(
        &pki,
        "SUBSCRIBED",
        Some("INITIAL_BUY"),
        Some(&transaction(json!({}))),
        Some(&renewal(json!({}))),
        json!({}),
    );
    let (status, _) = notify(&at_renewal, &old_body).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(events_of(&client, "cus_user1").await.len(), 1);

    // 5. A row left failed is processed again (Apple's retry after our 500).
    let uuid = next_uuid();
    let disabled_tx = transaction(json!({
        "transactionId": "2000000002",
        "originalTransactionId": "2000000001",
        "purchaseDate": T0 + 30 * DAY,
        "expiresDate": T0 + 60 * DAY,
        "signedDate": T0 + 31 * DAY,
    }));
    let disabled = notification_body(
        &pki,
        "DID_CHANGE_RENEWAL_STATUS",
        Some("AUTO_RENEW_DISABLED"),
        Some(&disabled_tx),
        Some(&renewal(json!({
            "autoRenewStatus": 0,
            "signedDate": T0 + 31 * DAY,
        }))),
        json!({ "notificationUUID": uuid, "signedDate": T0 + 31 * DAY }),
    );
    let id = format!(
        "ntf_{}",
        &fr_db::models::sha256_hex(&format!("app_ios\n{uuid}"))[..16]
    );
    client
        .execute(
            "insert into store_notifications (id, project_id, app_id, store, body, processed_at, \
             error, created_at) values ($1, $2, 'app_ios', 'app_store', 'stale', null, 'boom', $3)",
            &[&id, &PROJECT, &ms(T0 + 31 * DAY)],
        )
        .await
        .expect("a failed row");
    let at_change = router(&url, ms(T0 + 31 * DAY), Some(roots.clone()));
    let (status, answer) = notify(&at_change, &disabled).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(
        event_types(&client, "cus_user1").await,
        ["CANCELLATION", "RENEWAL"]
    );
    let row = client
        .query_one(
            "select body, error, processed_at from store_notifications where id = $1",
            &[&id],
        )
        .await
        .expect("the retried row");
    assert_eq!(row.get::<_, String>("body"), disabled);
    assert_eq!(row.get::<_, Option<String>>("error"), None);
    assert_eq!(
        row.get::<_, Option<DateTime<Utc>>>("processed_at"),
        Some(ms(T0 + 31 * DAY))
    );
    let unsubscribe: Option<DateTime<Utc>> = client
        .query_one(
            "select unsubscribe_detected_at from subscriptions where store_key = '2000000001'",
            &[],
        )
        .await
        .expect("the cancelled chain")
        .get(0);
    assert_eq!(unsubscribe, Some(ms(T0 + 31 * DAY)));

    // AUTO_RENEW_ENABLED is UNCANCELLATION.
    let enabled = notification_body(
        &pki,
        "DID_CHANGE_RENEWAL_STATUS",
        Some("AUTO_RENEW_ENABLED"),
        Some(&disabled_tx),
        Some(&renewal(json!({
            "autoRenewStatus": 1,
            "signedDate": T0 + 31 * DAY + 60_000,
        }))),
        json!({ "signedDate": T0 + 31 * DAY + 60_000 }),
    );
    let at_enabled = router(&url, ms(T0 + 31 * DAY + 60_000), Some(roots.clone()));
    let (status, _) = notify(&at_enabled, &enabled).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        event_types(&client, "cus_user1").await,
        ["CANCELLATION", "RENEWAL", "UNCANCELLATION"]
    );

    // 6. A refund of the older period does not touch the current one.
    let old_refund = transaction(json!({
        "revocationDate": T0 + 35 * DAY,
        "revocationReason": 0,
        "signedDate": T0 + 35 * DAY,
    }));
    let at_refund = router(&url, ms(T0 + 35 * DAY), Some(roots.clone()));
    let (status, _) = notify(
        &at_refund,
        &notification_body(&pki, "REFUND", None, Some(&old_refund), None, json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(events_of(&client, "cus_user1").await.len(), 3);
    let refunded: Option<DateTime<Utc>> = client
        .query_one(
            "select refunded_at from subscriptions where store_key = '2000000001'",
            &[],
        )
        .await
        .expect("the current chain")
        .get(0);
    assert_eq!(refunded, None);

    // 7. DID_FAIL_TO_RENEW/GRACE_PERIOD: BILLING_ISSUE, CANCELLATION(BILLING_ERROR), access to the grace end.
    let grace_end = T0 + 46 * DAY;
    let grace = notification_body(
        &pki,
        "DID_FAIL_TO_RENEW",
        Some("GRACE_PERIOD"),
        Some(&transaction(json!({
            "transactionId": "4000000001",
            "originalTransactionId": "4000000001",
            "signedDate": T0 + 30 * DAY + 60_000,
        }))),
        Some(&renewal(json!({
            "originalTransactionId": "4000000001",
            "isInBillingRetryPeriod": true,
            "gracePeriodExpiresDate": grace_end,
            "expirationIntent": 2,
        }))),
        json!({}),
    );
    let at_grace = router(&url, ms(T0 + 30 * DAY + 60_000), Some(roots.clone()));
    let (status, _) = notify(&at_grace, &grace).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        event_types(&client, "cus_user3").await,
        ["BILLING_ISSUE", "CANCELLATION"]
    );
    let events = events_of(&client, "cus_user3").await;
    let billing = events
        .iter()
        .find(|event| event["type"] == "BILLING_ISSUE")
        .expect("a billing issue event");
    assert_eq!(billing["grace_period_expiration_at_ms"], json!(grace_end));
    let cancellation = events
        .iter()
        .find(|event| event["type"] == "CANCELLATION")
        .expect("a cancellation event");
    assert_eq!(cancellation["cancel_reason"], "BILLING_ERROR");
    let row = client
        .query_one(
            "select billing_issues_detected_at, grace_period_expires_date, unsubscribe_detected_at \
             from subscriptions where store_key = '4000000001'",
            &[],
        )
        .await
        .expect("the grace chain");
    assert_eq!(
        row.get::<_, Option<DateTime<Utc>>>("billing_issues_detected_at"),
        Some(ms(T0 + 30 * DAY))
    );
    assert_eq!(
        row.get::<_, Option<DateTime<Utc>>>("grace_period_expires_date"),
        Some(ms(grace_end))
    );
    assert_eq!(
        row.get::<_, Option<DateTime<Utc>>>("unsubscribe_detected_at"),
        Some(ms(T0 + 30 * DAY))
    );
    let (status, info) = get(
        &at_grace,
        "/v1/subscribers/user3",
        &[("authorization", "Bearer appl_ntf_key")],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{info}");
    assert_eq!(
        info["subscriber"]["entitlements"]["pro"]["expires_date"],
        json!(iso(ms(grace_end)))
    );

    // 8. REFUND of the current period: CANCELLATION(CUSTOMER_SUPPORT), negative price; the reversal
    // restores access.
    let refund_at = T0 + 31 * DAY;
    let refunded_tx = transaction(json!({
        "transactionId": "5000000002",
        "originalTransactionId": "5000000002",
        "revocationDate": refund_at,
        "revocationReason": 0,
        "signedDate": refund_at,
    }));
    let at_refund = router(&url, ms(refund_at), Some(roots.clone()));
    let (status, _) = notify(
        &at_refund,
        &notification_body(&pki, "REFUND", None, Some(&refunded_tx), None, json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let events = events_of(&client, "cus_user4").await;
    let last = events.last().expect("the refund event");
    assert_eq!(last["type"], "CANCELLATION");
    assert_eq!(last["cancel_reason"], "CUSTOMER_SUPPORT");
    assert_eq!(last["price_in_purchased_currency"], json!(-9.99));
    let row = client
        .query_one(
            "select refunded_at from subscriptions where store_key = '5000000002'",
            &[],
        )
        .await
        .expect("the refunded chain");
    assert_eq!(
        row.get::<_, Option<DateTime<Utc>>>("refunded_at"),
        Some(ms(refund_at))
    );
    let refund_row = client
        .query_one(
            "select kind, revenue_usd from transactions where customer_id = 'cus_user4' \
             and kind = 'refund'",
            &[],
        )
        .await
        .expect("the refund ledger row");
    assert_eq!(refund_row.get::<_, f64>("revenue_usd"), -9.99);

    let reversed_tx = transaction(json!({
        "transactionId": "5000000002",
        "originalTransactionId": "5000000002",
        "signedDate": refund_at + DAY,
    }));
    let at_reversed = router(&url, ms(refund_at + DAY), Some(roots.clone()));
    let (status, _) = notify(
        &at_reversed,
        &notification_body(
            &pki,
            "REFUND_REVERSED",
            None,
            Some(&reversed_tx),
            None,
            json!({}),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let events = events_of(&client, "cus_user4").await;
    assert_eq!(
        events.last().expect("REFUND_REVERSED")["type"],
        "REFUND_REVERSED"
    );
    let row = client
        .query_one(
            "select refunded_at from subscriptions where store_key = '5000000002'",
            &[],
        )
        .await
        .expect("the restored chain");
    assert_eq!(row.get::<_, Option<DateTime<Utc>>>("refunded_at"), None);

    // 9. track_new_purchases: an unknown purchase becomes an anonymous customer with its event.
    let tracked_tx = transaction(json!({
        "transactionId": "5000000001",
        "originalTransactionId": "5000000001",
        "bundleId": "com.example.tracker",
        "offerType": 1,
        "offerDiscountType": "FREE_TRIAL",
        "price": 0,
        "signedDate": T0,
    }));
    let tracked = notification_body(
        &pki,
        "SUBSCRIBED",
        Some("INITIAL_BUY"),
        Some(&tracked_tx),
        None,
        json!({}),
    );
    let (status, _) = notify_app(&at_t0, "app_track", &tracked).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(last_notification(&client, "app_track").await, Some(ms(T0)));
    let tracked = client
        .query_one(
            "select s.store_key, s.is_sandbox, s.period_type, c.original_app_user_id \
             from subscriptions s join customers c on c.id = s.customer_id \
             where s.project_id = $1 and s.store_key = '5000000001'",
            &[&PROJECT],
        )
        .await
        .expect("the tracked purchase");
    assert_eq!(tracked.get::<_, String>("period_type"), "trial");
    assert!(
        tracked
            .get::<_, String>("original_app_user_id")
            .starts_with("$RCAnonymousID:")
    );

    // 10. appAccountToken attaches a purchase to the customer it names.
    let token = "8d5c6f7e-1111-4222-8333-944455556666";
    let coins = transaction(json!({
        "transactionId": "3000000002",
        "originalTransactionId": "3000000002",
        "productId": "coins_100",
        "type": "Consumable",
        "expiresDate": null,
        "appAccountToken": token,
        "signedDate": T0,
    }));
    let charge = notification_body(&pki, "ONE_TIME_CHARGE", None, Some(&coins), None, json!({}));
    let (status, _) = notify(&at_t0, &charge).await;
    assert_eq!(status, StatusCode::OK);
    let purchase = client
        .query_one(
            "select customer_id, is_consumable, store_transaction_id from non_subscriptions \
             where project_id = $1 and store_transaction_id = '3000000002'",
            &[&PROJECT],
        )
        .await
        .expect("the one-time purchase");
    assert_eq!(purchase.get::<_, String>("customer_id"), "cus_token");
    assert!(purchase.get::<_, bool>("is_consumable"));
    assert_eq!(
        event_types(&client, "cus_token").await,
        ["NON_RENEWING_PURCHASE"]
    );
    // A refund of that one-time purchase is a CANCELLATION too, and its reversal restores it.
    let coins_refund = transaction(json!({
        "transactionId": "3000000002",
        "originalTransactionId": "3000000002",
        "productId": "coins_100",
        "type": "Consumable",
        "expiresDate": null,
        "appAccountToken": token,
        "revocationDate": T0 + DAY,
        "revocationReason": 0,
        "signedDate": T0 + DAY,
    }));
    let at_coin_refund = router(&url, ms(T0 + DAY), Some(roots.clone()));
    let (status, _) = notify(
        &at_coin_refund,
        &notification_body(&pki, "REFUND", None, Some(&coins_refund), None, json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let events = events_of(&client, "cus_token").await;
    let last = events.last().expect("the one-time refund");
    assert_eq!(last["type"], "CANCELLATION");
    assert_eq!(last["cancel_reason"], "CUSTOMER_SUPPORT");
    let refunded: Option<DateTime<Utc>> = client
        .query_one(
            "select refunded_at from non_subscriptions where store_transaction_id = '3000000002'",
            &[],
        )
        .await
        .expect("the refunded purchase")
        .get(0);
    assert_eq!(refunded, Some(ms(T0 + DAY)));
    let coins_reversed = transaction(json!({
        "transactionId": "3000000002",
        "originalTransactionId": "3000000002",
        "productId": "coins_100",
        "type": "Consumable",
        "expiresDate": null,
        "appAccountToken": token,
        "signedDate": T0 + 2 * DAY,
    }));
    let at_coin_reversed = router(&url, ms(T0 + 2 * DAY), Some(roots.clone()));
    let (status, _) = notify(
        &at_coin_reversed,
        &notification_body(
            &pki,
            "REFUND_REVERSED",
            None,
            Some(&coins_reversed),
            None,
            json!({}),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let refunded: Option<DateTime<Utc>> = client
        .query_one(
            "select refunded_at from non_subscriptions where store_transaction_id = '3000000002'",
            &[],
        )
        .await
        .expect("the restored purchase")
        .get(0);
    assert_eq!(refunded, None);

    // 11. An unknown purchase on an app without track_new_purchases creates nothing.
    let other_tx = transaction(json!({
        "transactionId": "6000000001",
        "originalTransactionId": "6000000001",
        "bundleId": "com.example.other",
        "signedDate": T0,
    }));
    let other = notification_body(
        &pki,
        "SUBSCRIBED",
        Some("INITIAL_BUY"),
        Some(&other_tx),
        None,
        json!({}),
    );
    let (status, _) = notify_app(&at_t0, "app_other", &other).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(last_notification(&client, "app_other").await, None);
    assert_eq!(
        client
            .query_one(
                "select count(*) from subscriptions where store_key = '6000000001'",
                &[],
            )
            .await
            .expect("count")
            .get::<_, i64>(0),
        0
    );

    // 12. Xcode payloads verify against the app's StoreKit test certificate, with Apple's roots.
    let xcode_pki = make_pki();
    client
        .execute(
            "update apps set credentials = $1 where id = 'app_xcode'",
            &[&json!({ "xcode_certificate": pem(&xcode_pki.root_der) })],
        )
        .await
        .expect("the Xcode certificate");
    let xcode_tx = transaction(json!({
        "transactionId": "7000000001",
        "originalTransactionId": "7000000001",
        "bundleId": "com.example.xcode",
        "environment": "Xcode",
        "signedDate": T0,
    }));
    let xcode = notification_body(
        &xcode_pki,
        "SUBSCRIBED",
        Some("INITIAL_BUY"),
        Some(&xcode_tx),
        None,
        json!({}),
    );
    // No test override here: only Apple Root CA - G3 and the app's Xcode root are trusted.
    let at_xcode = router(&url, ms(T0), None);
    let (status, answer) = notify_app(&at_xcode, "app_xcode", &xcode).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let row = client
        .query_one(
            "select type, environment, error from store_notifications \
             where app_id = 'app_xcode' limit 1",
            &[],
        )
        .await
        .expect("the Xcode row");
    assert_eq!(row.get::<_, String>("type"), "SUBSCRIBED");
    assert_eq!(
        row.get::<_, Option<String>>("environment").as_deref(),
        Some("xcode")
    );
    assert_eq!(row.get::<_, Option<String>>("error"), None);

    // 13. Rejected requests: untrusted root, bad JSON, missing payload, broken JWS, other bundle,
    // expired certificate.
    let app_before = last_notification(&client, "app_ios").await;
    let forged_pki = make_pki();
    let forged = notification_body(
        &forged_pki,
        "DID_RENEW",
        None,
        Some(&renewed),
        None,
        json!({}),
    );
    let (status, answer) = notify(&at_renewal, &forged).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        answer["error"],
        "The signed payload is not valid: The certificate chain does not lead to a trusted root."
    );
    assert_eq!(last_notification(&client, "app_ios").await, app_before);
    let rejected = client
        .query_one(
            "select body, error, rejected, processed_at from store_notifications \
             where app_id = 'app_ios' and rejected order by created_at desc, id desc limit 1",
            &[],
        )
        .await
        .expect("the rejected row");
    assert_eq!(rejected.get::<_, String>("body"), forged);
    assert_eq!(
        rejected.get::<_, String>("error"),
        "rejected: The signed payload is not valid: The certificate chain does not lead to a trusted root."
    );
    assert!(rejected.get::<_, bool>("rejected"));
    assert!(
        rejected
            .get::<_, Option<DateTime<Utc>>>("processed_at")
            .is_some()
    );

    for (body, message) in [
        ("{nope", "The body is not JSON."),
        ("{}", "signedPayload is missing."),
        (
            r#"{"signedPayload":"a.b.c"}"#,
            "The signed payload is not valid: Malformed JWS.",
        ),
    ] {
        let (status, answer) = notify(&at_renewal, body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(answer["error"], message, "{body}");
    }

    let wrong_bundle = notification_body(
        &pki,
        "DID_RENEW",
        None,
        Some(&transaction(json!({
            "bundleId": "com.evil.app",
            "signedDate": T0 + 30 * DAY,
        }))),
        None,
        json!({}),
    );
    let (status, answer) = notify(&at_renewal, &wrong_bundle).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        answer["error"],
        "The notification is for bundle id com.evil.app, not com.example.scanner."
    );

    let expired = notification_body(
        &pki,
        "TEST",
        None,
        None,
        None,
        json!({ "signedDate": 2_240_524_800_000i64 }),
    );
    let (status, answer) = notify(&at_renewal, &expired).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        answer["error"],
        "The signed payload is not valid: A certificate in the chain is expired or not yet valid."
    );

    // 14. Unknown app and a non-App-Store app are 404.
    let (status, answer) = notify_app(&at_renewal, "nope", "{}").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(answer, json!({ "error": "Unknown App Store app." }));
    let (status, answer) = notify_app(&at_renewal, "app_test", "{}").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(answer, json!({ "error": "Unknown App Store app." }));

    // 15. Rejected requests are rate limited per (app, IP /64): 30, then 429.
    let ip = [("cf-connecting-ip", "203.0.113.9")];
    for index in 0..30 {
        let (status, _, _) = post(
            &at_renewal,
            "/v1/notifications/apple/app_burst",
            &ip,
            &format!("{{nope {index}"),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "rejected request {index}");
    }
    let (status, _, answer) = post(
        &at_renewal,
        "/v1/notifications/apple/app_burst",
        &ip,
        "{nope 30",
    )
    .await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{answer}");
    assert_eq!(
        answer,
        json!({
            "code": 7000,
            "message": "Too many rejected notifications from this address. Try again later.",
        })
    );
    // Another address has its own bucket.
    let (status, _, _) = post(
        &at_renewal,
        "/v1/notifications/apple/app_burst",
        &[("cf-connecting-ip", "203.0.113.10")],
        "{nope other",
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(notification_count(&client, "app_burst", true).await, 31);
}

// ---- Forwarding (`apps.notification_forward_url`) -------------------------------------------------

/// `(rejected, forward_status)` of every `app_ios` row, oldest first.
async fn forwards_of(client: &Client) -> Vec<(bool, Option<i32>)> {
    client
        .query(
            "select rejected, forward_status from store_notifications where app_id = 'app_ios' \
             order by created_at, id",
            &[],
        )
        .await
        .expect("the notification rows")
        .into_iter()
        .map(|row| (row.get("rejected"), row.get("forward_status")))
        .collect()
}

/// The Apple `forward()`: every delivery is posted raw with the request's content type and its
/// answer recorded, a replay and a rejected request (within the limit) included, as in the
/// TypeScript (which stores each delivery as a new row). It has no outbound guard, even on Cloud.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn apple_notifications_are_forwarded_with_their_content_type() {
    let database = TestDatabase::start("").await;
    let url = database.url();
    let client = connect_ready(&url).await;
    client
        .batch_execute(SEED)
        .await
        .expect("apply the notification seed");
    set_forward_url(&client, "app_ios", "https://10.0.0.9/apple").await;
    let pki = make_pki();
    let forward = FakeForward::answering(201);
    let router = fr_api::router_with_state(
        AppState::with_clock(&url, ms(T0))
            .with_edition(fr_api::Edition::Cloud)
            .with_apple_test_roots(vec![pki.root_der.clone()])
            .with_export_transport(forward.clone()),
    );
    let content_type = [("content-type", "application/json; charset=utf-8")];

    let body = notification_body(&pki, "TEST", None, None, None, json!({}));
    let (status, _, answer) = post(
        &router,
        "/v1/notifications/apple/app_ios",
        &content_type,
        &body,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let requests = forward.requests();
    assert_eq!(requests.len(), 1, "{requests:?}");
    assert_eq!(requests[0].method, "POST");
    assert_eq!(requests[0].url, "https://10.0.0.9/apple");
    assert_eq!(
        forward.follows(),
        vec![true],
        "the TypeScript fetch default follows redirects"
    );
    assert_eq!(requests[0].body, body);
    assert_eq!(
        requests[0].headers,
        vec![(
            "content-type".to_owned(),
            "application/json; charset=utf-8".to_owned()
        )]
    );
    assert_eq!(forwards_of(&client).await, vec![(false, Some(201))]);

    // A replay of the processed notification is acknowledged without applying it, and forwarded.
    let (status, _, answer) = post(
        &router,
        "/v1/notifications/apple/app_ios",
        &content_type,
        &body,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer, json!({ "ok": true }));
    assert_eq!(forward.requests().len(), 2);

    // A body Apple did not sign is a rejected request, still forwarded within the limit.
    let unsigned = r#"{"signedPayload":"not.a.jws"}"#;
    let (status, _, answer) = post(
        &router,
        "/v1/notifications/apple/app_ios",
        &content_type,
        unsigned,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
    let requests = forward.requests();
    assert_eq!(requests.len(), 3);
    assert_eq!(requests[2].body, unsigned);
    let mut rows = forwards_of(&client).await;
    rows.sort();
    assert_eq!(rows, vec![(false, Some(201)), (true, Some(201))]);
}

/// `apps/server/test/import.test.ts` "a chain the source split after a lapse": the export keyed the
/// second half by a transaction Apple never reports as an original id (5000000009, chain 5000000001).
/// A store notification for the current transaction re-keys that row instead of dropping the
/// notification as unknown; a chain whose original id the store confirmed is left alone.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_notification_re_keys_an_imported_chain_split_after_a_lapse() {
    let database = TestDatabase::start("").await;
    let url = database.url();
    let client = connect_ready(&url).await;
    client
        .batch_execute(SEED)
        .await
        .expect("apply the notification seed");
    client
        .batch_execute(
            "insert into customers (id, project_id, original_app_user_id, first_seen, last_seen) values \
               ('cus_imp', 'proj_ntf', 'imported', '2026-08-01T12:00:00.000Z', '2026-08-01T12:00:00.000Z');
             insert into customer_aliases (project_id, app_user_id, customer_id, created_at) values \
               ('proj_ntf', 'imported', 'cus_imp', '2026-08-01T12:00:00.000Z');
             insert into subscriptions (id, project_id, customer_id, app_id, store, store_key, \
               product_identifier, is_sandbox, purchase_date, original_purchase_date, expires_date, \
               period_type, ownership_type, store_transaction_id, original_transaction_id, \
               price_amount, price_currency, price_usd, updated_at) values \
               ('sub_imp', 'proj_ntf', 'cus_imp', 'app_ios', 'app_store', '5000000009', 'pro_monthly', \
                0, '2026-09-01T12:00:00.000Z', '2026-08-02T12:00:00.000Z', '2026-10-01T12:00:00.000Z', \
                'normal', 'PURCHASED', '5000000009', null, 9.99, 'USD', 9.99, '2026-09-01T12:00:00.000Z'), \
               ('sub_confirmed', 'proj_ntf', 'cus_imp', 'app_ios', 'app_store', '6000000001', 'pro_monthly', \
                0, '2026-08-20T12:00:00.000Z', '2026-08-20T12:00:00.000Z', '2026-09-20T12:00:00.000Z', \
                'normal', 'PURCHASED', '6000000001', '6000000001', 9.99, 'USD', 9.99, '2026-08-20T12:00:00.000Z');",
        )
        .await
        .expect("seed the imported chains");

    let pki = make_pki();
    let now = T0 + DAY;
    let router = router(&url, ms(now), Some(vec![pki.root_der.clone()]));
    let current = transaction(json!({
        "transactionId": "5000000009",
        "originalTransactionId": "5000000001",
        "originalPurchaseDate": T0 - 120 * DAY,
        "purchaseDate": T0,
        "expiresDate": T0 + 30 * DAY,
    }));
    let body = notification_body(
        &pki,
        "DID_CHANGE_RENEWAL_STATUS",
        Some("AUTO_RENEW_DISABLED"),
        Some(&current),
        Some(&renewal(json!({
            "originalTransactionId": "5000000001",
            "autoRenewStatus": 0,
        }))),
        json!({ "signedDate": now }),
    );
    let (status, answer) = notify(&router, &body).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(event_types(&client, "cus_imp").await, vec!["CANCELLATION"]);
    let chains: Vec<(String, Option<String>)> = client
        .query(
            "select store_key, original_transaction_id from subscriptions \
             where customer_id = 'cus_imp' order by store_key",
            &[],
        )
        .await
        .expect("subscriptions")
        .iter()
        .map(|row| (row.get("store_key"), row.get("original_transaction_id")))
        .collect();
    assert_eq!(
        chains,
        [
            ("5000000001".to_owned(), Some("5000000001".to_owned())),
            ("6000000001".to_owned(), Some("6000000001".to_owned())),
        ]
    );
}
