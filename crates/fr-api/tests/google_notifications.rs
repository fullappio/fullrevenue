//! `POST /v1/notifications/google/{app_id}` (Google Play real-time developer notifications) against
//! a real database, with a fake Play Developer API behind the injected gateway.
//!
//! It opens a temp SQLite file with the generated schema, seeds [`SEED`] (one project, the Play
//! apps, the catalog, a customer that owns a subscription and one that owns a one-time purchase),
//! and posts Pub/Sub push envelopes through the axum router with `tower::ServiceExt::oneshot`.
//!
//! What it proves, against `apps/server/test/google.test.ts`:
//! - `app_play`'s Play service account is only in `apps.secrets` (sealed with the TypeScript
//!   service), so every Play re-read proves the route opened it;
//! - `TEST` is acknowledged and moves `apps.last_notification_at`; the same message id is
//!   `duplicate` and records nothing again;
//! - `SUBSCRIPTION_RENEWED` re-reads `purchases.subscriptionsv2`, applies the new period through the
//!   receipt pipeline (subscription, transaction, RENEWAL) and acknowledges it, with
//!   type/subtype/environment on the row; the same state notified again adds no event;
//! - a one-time `PURCHASED` records `NON_RENEWING_PURCHASE` and acknowledges the non-consumable;
//! - a voided subscription refunds its current period (CANCELLATION, negative ledger row, access
//!   ends) and a voided one-time purchase refunds the seeded purchase;
//! - an unknown purchase is `unknown_purchase` and creates nothing without `track_new_purchases`,
//!   and becomes an anonymous customer with it;
//! - a Google 500 is a 500 with the retry body and `processed_at` null; the redelivery is processed;
//! - unreadable data, another package and an invalid purchase token without push authentication are
//!   `ignored`/`invalid_token` (200) and kept as rejected requests under an id that cannot take a
//!   real message id; rejected requests are capped at 30 per (app, IP) per window;
//! - an unknown or non-Play app is 404, and a body that is not a Pub/Sub envelope is 400;
//! - with `pubsub_audience`, a missing, wrongly-addressed or wrongly-signed push is 401 and kept as
//!   a rejected request, while a valid Google OIDC token is accepted; an invalid purchase token
//!   under push authentication is a final `invalid_token` row, not a rejected request.

use std::collections::HashMap;

use std::sync::{Arc, Mutex, MutexGuard};

use axum::Router;
use axum::body::Body;
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use chrono::{DateTime, Utc};
use fr_api::{
    AppState, GoogleJwksSource, JwksFuture, PlayFuture, PlayGateway, PlayTokenFuture,
    PlayTokenSource,
};
use fr_db::Client;
use fr_db::Executor;
use http::{HeaderMap, Method, Request, StatusCode, header};

use fr_stores::google::api::{
    PlayRequest, PlayResponse, ProductPurchase, ServiceAccount, SubscriptionPurchaseV2,
    SubscriptionV1,
};
use fr_stores::google_oidc::{Jwks, RsaJwk};
use fr_test_support::{TestDb as TestDatabase, connect_ready};
use rsa::pkcs1v15::SigningKey;
use rsa::signature::{SignatureEncoding, Signer};
use rsa::traits::PublicKeyParts;
use rsa::{RsaPrivateKey, RsaPublicKey};
use serde_json::{Value, json};
use sha2::Sha256;
use tower::ServiceExt;

mod forward_common;
use forward_common::{FakeForward, header as forward_header, set_forward_url};

/// 2026-09-01T12:00:00Z, the first purchase in every fixture.
const T0: i64 = 1_788_264_000_000;
/// One day in milliseconds.
const DAY: i64 = 86_400_000;
const PROJECT: &str = "proj_google";
const PKG: &str = "com.example.scanner";

/// The seed, also applied by hand to compare against the TypeScript server.
const SEED: &str = include_str!("sqlite/google_notifications_seed.sql");

fn ms(value: i64) -> DateTime<Utc> {
    DateTime::from_timestamp_millis(value).expect("a valid timestamp")
}

fn t0() -> DateTime<Utc> {
    ms(T0)
}

fn at(days: i64) -> DateTime<Utc> {
    ms(T0 + days * DAY)
}

fn stamp(value: DateTime<Utc>) -> String {
    value.to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

// ---- The fake Play Developer API ---------------------------------------------------------------

#[derive(Default)]
struct FakeGoogle {
    subs: HashMap<String, SubscriptionPurchaseV2>,
    products: HashMap<String, ProductPurchase>,
    v1: HashMap<String, SubscriptionV1>,
    acks: Vec<String>,
    calls: Vec<PlayRequest>,
    /// Answer every Play call with a 500 (a Google outage).
    fail: bool,
}

#[derive(Clone, Default)]
struct FakePlay(Arc<Mutex<FakeGoogle>>);

impl FakePlay {
    fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> MutexGuard<'_, FakeGoogle> {
        self.0.lock().expect("the fake Play mutex")
    }

    fn set_subscription(&self, token: &str, value: Value) {
        self.lock().subs.insert(
            token.to_owned(),
            serde_json::from_value(value).expect("a SubscriptionPurchaseV2"),
        );
    }

    fn set_product(&self, sku: &str, token: &str, value: Value) {
        self.lock().products.insert(
            format!("{sku}|{token}"),
            serde_json::from_value(value).expect("a ProductPurchase"),
        );
    }

    fn set_v1(&self, token: &str, value: Value) {
        self.lock().v1.insert(
            token.to_owned(),
            serde_json::from_value(value).expect("a SubscriptionV1"),
        );
    }

    fn outage(&self, fail: bool) {
        self.lock().fail = fail;
    }

    fn acks(&self) -> Vec<String> {
        self.lock().acks.clone()
    }
}

fn google_error(status: u16, message: &str, reason: &str) -> PlayResponse {
    PlayResponse::json(
        status,
        json!({ "error": { "code": status, "message": message, "errors": [{ "reason": reason, "message": message }] } })
            .to_string(),
    )
}

impl PlayGateway for FakePlay {
    fn send<'a>(&'a self, request: PlayRequest) -> PlayFuture<'a> {
        let inner = Arc::clone(&self.0);
        Box::pin(async move {
            let mut fake = inner.lock().expect("the fake Play mutex");
            fake.calls.push(request.clone());
            if fake.fail {
                return Ok(google_error(500, "backend error", "backendError"));
            }
            let url = &request.url;
            let rest = url
                .split_once("/applications/")
                .map(|(_, rest)| rest)
                .ok_or_else(|| format!("unexpected Play URL: {url}"))?;
            let (_package, path) = rest
                .split_once('/')
                .ok_or_else(|| format!("unexpected Play URL: {url}"))?;
            let segments: Vec<&str> = path.split('/').collect();
            match segments.as_slice() {
                ["purchases", "subscriptionsv2", "tokens", token] => match fake.subs.get(*token) {
                    Some(subscription) => Ok(PlayResponse::json(
                        200,
                        serde_json::to_string(subscription).expect("JSON"),
                    )),
                    None => Ok(google_error(
                        404,
                        "The purchase token was not found.",
                        "notFound",
                    )),
                },
                [
                    "purchases",
                    "subscriptions",
                    subscription_id,
                    "tokens",
                    action,
                ] => {
                    if let Some(token) = action.strip_suffix(":acknowledge") {
                        fake.acks
                            .push(format!("subscription:{subscription_id}:{token}"));
                        return Ok(PlayResponse::empty(204));
                    }
                    match fake.v1.get(*action) {
                        Some(v1) => Ok(PlayResponse::json(
                            200,
                            serde_json::to_string(v1).expect("JSON"),
                        )),
                        None => Ok(google_error(404, "not found", "notFound")),
                    }
                }
                ["purchases", "products", sku, "tokens", action] => {
                    if let Some(token) = action.strip_suffix(":acknowledge") {
                        fake.acks.push(format!("product:{sku}:{token}"));
                        return Ok(PlayResponse::empty(204));
                    }
                    match fake.products.get(&format!("{sku}|{action}")) {
                        Some(product) => Ok(PlayResponse::json(
                            200,
                            serde_json::to_string(product).expect("JSON"),
                        )),
                        None => Ok(google_error(400, "Invalid Value", "invalid")),
                    }
                }
                _ => Ok(google_error(404, "unknown endpoint", "notFound")),
            }
        })
    }
}

/// A Play access token for every service account (the real assertion and cache are a deployment
/// seam; see `google_client`).
struct StaticToken;

impl PlayTokenSource for StaticToken {
    fn access_token<'a>(&'a self, _account: &'a ServiceAccount) -> PlayTokenFuture<'a> {
        Box::pin(async { Ok("ya29.test-token".to_owned()) })
    }
}

/// A fixed Google OIDC certificate set.
struct FixedJwks(Jwks);

impl GoogleJwksSource for FixedJwks {
    fn fetch<'a>(&'a self) -> JwksFuture<'a> {
        let jwks = self.0.clone();
        Box::pin(async move { Ok(jwks) })
    }
}

// ---- Play fixtures -----------------------------------------------------------------------------

fn subscription(order: &str, start: DateTime<Utc>, expiry: DateTime<Utc>, ack: bool) -> Value {
    json!({
        "kind": "androidpublisher#subscriptionPurchaseV2",
        "regionCode": "US",
        "startTime": stamp(start),
        "subscriptionState": "SUBSCRIPTION_STATE_ACTIVE",
        "latestOrderId": order,
        "acknowledgementState": if ack {
            "ACKNOWLEDGEMENT_STATE_ACKNOWLEDGED"
        } else {
            "ACKNOWLEDGEMENT_STATE_PENDING"
        },
        "lineItems": [{
            "productId": "pro",
            "expiryTime": stamp(expiry),
            "latestSuccessfulOrderId": order,
            "autoRenewingPlan": {
                "autoRenewEnabled": true,
                "recurringPrice": { "currencyCode": "USD", "units": "9", "nanos": 990000000 }
            },
            "offerDetails": { "basePlanId": "monthly", "offerTags": [] }
        }]
    })
}

fn product(order: &str, purchased_at: DateTime<Utc>) -> Value {
    json!({
        "purchaseTimeMillis": purchased_at.timestamp_millis().to_string(),
        "purchaseState": 0,
        "acknowledgementState": 0,
        "orderId": order,
        "regionCode": "US"
    })
}

fn note_subscription(notification_type: i64, token: &str) -> Value {
    json!({
        "subscriptionNotification": {
            "version": "1.0",
            "notificationType": notification_type,
            "purchaseToken": token,
            "subscriptionId": "pro"
        }
    })
}

fn note_one_time(notification_type: i64, token: &str, sku: &str) -> Value {
    json!({
        "oneTimeProductNotification": {
            "version": "1.0",
            "notificationType": notification_type,
            "purchaseToken": token,
            "sku": sku
        }
    })
}

fn note_voided(token: &str, order: &str, product_type: i64, refund_type: i64) -> Value {
    json!({
        "voidedPurchaseNotification": {
            "purchaseToken": token,
            "orderId": order,
            "productType": product_type,
            "refundType": refund_type
        }
    })
}

/// `rtdn`: the Pub/Sub envelope of `google-helpers.ts`.
fn envelope(notification: Value, message_id: &str, now: DateTime<Utc>) -> String {
    let mut payload = json!({
        "version": "1.0",
        "packageName": PKG,
        "eventTimeMillis": now.timestamp_millis().to_string(),
    });
    if let (Some(payload), Some(notification)) = (payload.as_object_mut(), notification.as_object())
    {
        for (key, value) in notification {
            payload.insert(key.clone(), value.clone());
        }
    }
    let data = STANDARD.encode(serde_json::to_vec(&payload).expect("JSON"));
    json!({
        "message": { "data": data, "messageId": message_id, "publishTime": stamp(now) },
        "subscription": "projects/scanner/subscriptions/play-rtdn"
    })
    .to_string()
}

fn raw_envelope(data: &str, message_id: &str) -> String {
    json!({ "message": { "data": data, "messageId": message_id } }).to_string()
}

// ---- Requests ----------------------------------------------------------------------------------

/// Key A of `fr-secrets/vectors/vectors.json`: `apps.secrets` of `app_play` is sealed with it.
const SECRETS_KEY: &str = "AwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwM=";

fn router(
    url: &str,
    now: DateTime<Utc>,
    fake: &FakePlay,
    jwks: Option<Arc<dyn GoogleJwksSource>>,
) -> Router {
    let mut state = AppState::with_clock(url, now)
        .with_encryption_key(Some(SECRETS_KEY.to_owned()))
        .with_play_gateway(Arc::new(fake.clone()))
        .with_play_tokens(Arc::new(StaticToken));
    if let Some(jwks) = jwks {
        state = state.with_google_jwks(jwks);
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
    // The forwards queued for after the answer (`flushStoreForwards()`).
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

async fn notify(router: &Router, app: &str, body: &str) -> (StatusCode, Value) {
    let (status, _, body) = post(
        router,
        &format!("/v1/notifications/google/{app}"),
        &[],
        body,
    )
    .await;
    (status, body)
}

async fn notify_with(
    router: &Router,
    app: &str,
    headers: &[(&str, &str)],
    body: &str,
) -> (StatusCode, Value) {
    let (status, _, body) = post(
        router,
        &format!("/v1/notifications/google/{app}"),
        headers,
        body,
    )
    .await;
    (status, body)
}

// ---- Database assertions -----------------------------------------------------------------------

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

async fn notification_row(client: &Client, app: &str) -> (String, Option<String>, Option<String>) {
    let row = client
        .query_one(
            "select type, subtype, environment from store_notifications \
             where app_id = $1 and not rejected order by created_at desc, id desc limit 1",
            &[&app],
        )
        .await
        .expect("the notification row");
    (row.get("type"), row.get("subtype"), row.get("environment"))
}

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

// ---- OIDC tokens -------------------------------------------------------------------------------

fn rsa_keypair() -> (RsaPrivateKey, RsaPublicKey) {
    let private = RsaPrivateKey::new(&mut rand::thread_rng(), 2048).expect("an RSA key");
    let public = RsaPublicKey::from(&private);
    (private, public)
}

fn jwk(public: &RsaPublicKey, kid: &str) -> RsaJwk {
    RsaJwk {
        kty: "RSA".to_owned(),
        kid: Some(kid.to_owned()),
        alg: Some("RS256".to_owned()),
        n: URL_SAFE_NO_PAD.encode(public.n().to_bytes_be()),
        e: URL_SAFE_NO_PAD.encode(public.e().to_bytes_be()),
    }
}

fn push_token(private: &RsaPrivateKey, aud: &str, email: &str, now: DateTime<Utc>) -> String {
    let header = json!({ "alg": "RS256", "kid": "push-1", "typ": "JWT" });
    let claims = json!({
        "iss": "https://accounts.google.com",
        "aud": aud,
        "exp": now.timestamp() + 3600,
        "iat": now.timestamp() - 60,
        "email": email,
        "email_verified": true,
    });
    let header = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&header).expect("header"));
    let claims = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&claims).expect("claims"));
    let signing_input = format!("{header}.{claims}");
    let signature: rsa::pkcs1v15::Signature =
        SigningKey::<Sha256>::new(private.clone()).sign(signing_input.as_bytes());
    format!(
        "{signing_input}.{}",
        URL_SAFE_NO_PAD.encode(signature.to_vec())
    )
}

// ---- Tests -------------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn google_notifications_follow_the_typescript_route() {
    let database = TestDatabase::start("").await;
    let url = database.url();
    let client = connect_ready(&url).await;
    client
        .batch_execute(SEED)
        .await
        .expect("apply the notification seed");
    drop(client);

    let fake = FakePlay::new();
    fake.set_subscription(
        "tok_pro_1",
        subscription("GPA.1000-0000-0000-00001", t0(), at(30), true),
    );
    let client = connect_ready(&url).await;

    // 1. TEST: acknowledged, last received moves, no event.
    let router_t0 = router(&url, t0(), &fake, None);
    let body = envelope(
        json!({ "testNotification": { "version": "1.0" } }),
        "m-test-1",
        t0(),
    );
    let (status, answer) = notify(&router_t0, "app_play", &body).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer, json!({ "status": "processed" }));
    assert_eq!(last_notification(&client, "app_play").await, Some(t0()));
    let row = client
        .query_one(
            "select type, subtype, environment, error, rejected, processed_at, body \
             from store_notifications where app_id = 'app_play' limit 1",
            &[],
        )
        .await
        .expect("the TEST row");
    assert_eq!(row.get::<_, String>("type"), "TEST");
    assert_eq!(row.get::<_, Option<String>>("subtype"), None);
    assert_eq!(row.get::<_, Option<String>>("environment"), None);
    assert_eq!(row.get::<_, Option<String>>("error"), None);
    assert!(!row.get::<_, bool>("rejected"));
    assert_eq!(
        row.get::<_, Option<DateTime<Utc>>>("processed_at"),
        Some(t0())
    );
    assert_eq!(row.get::<_, String>("body"), body);
    assert!(events_of(&client, "cus_user1").await.is_empty());
    // Pub/Sub redelivery of the same message id is a duplicate and records nothing again.
    let (status, answer) = notify(&router_t0, "app_play", &body).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer, json!({ "status": "duplicate" }));
    assert_eq!(notification_count(&client, "app_play", false).await, 1);

    // 2. A renewal re-reads the subscription, moves the period, records RENEWAL and acknowledges.
    let renewal_at = at(30) + chrono::Duration::minutes(5);
    let renewed_order = "GPA.1000-0000-0000-00001..0";
    fake.set_subscription("tok_pro_1", subscription(renewed_order, t0(), at(60), true));
    let router_renewal = router(&url, renewal_at, &fake, None);
    let renewal = envelope(note_subscription(2, "tok_pro_1"), "m-renew-1", renewal_at);
    let (status, answer) = notify(&router_renewal, "app_play", &renewal).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer, json!({ "status": "processed" }));
    assert_eq!(
        last_notification(&client, "app_play").await,
        Some(renewal_at)
    );
    let (kind, subtype, environment) = notification_row(&client, "app_play").await;
    assert_eq!(kind, "SUBSCRIPTION_RENEWED");
    assert_eq!(subtype.as_deref(), Some("pro"));
    assert_eq!(environment.as_deref(), Some("production"));
    let subscription_row = client
        .query_one(
            "select store_transaction_id, expires_date, price_amount, price_currency \
             from subscriptions where project_id = $1 and store = 'play_store' and store_key = 'tok_pro_1'",
            &[&PROJECT],
        )
        .await
        .expect("the renewed chain");
    assert_eq!(
        subscription_row.get::<_, Option<String>>("store_transaction_id"),
        Some(renewed_order.to_owned())
    );
    assert_eq!(
        subscription_row.get::<_, Option<DateTime<Utc>>>("expires_date"),
        Some(at(60))
    );
    assert_eq!(
        subscription_row.get::<_, Option<f64>>("price_amount"),
        Some(9.99)
    );
    let events = events_of(&client, "cus_user1").await;
    assert_eq!(events.len(), 1, "{events:?}");
    assert_eq!(events[0]["type"], "RENEWAL");
    assert_eq!(events[0]["transaction_id"], renewed_order);
    assert_eq!(
        events[0]["original_transaction_id"],
        "GPA.1000-0000-0000-00001"
    );
    assert_eq!(events[0]["price_in_purchased_currency"], json!(9.99));
    assert_eq!(events[0]["store"], "PLAY_STORE");
    assert_eq!(events[0]["environment"], "PRODUCTION");
    let transactions = client
        .query(
            "select kind, revenue_usd from transactions where customer_id = 'cus_user1'",
            &[],
        )
        .await
        .expect("the renewal ledger row");
    assert_eq!(transactions.len(), 1);
    assert_eq!(transactions[0].get::<_, String>("kind"), "renewal");
    assert_eq!(transactions[0].get::<_, f64>("revenue_usd"), 9.99);
    // The same state again (a second notification with another message id) records no new event.
    let again = envelope(note_subscription(2, "tok_pro_1"), "m-renew-2", renewal_at);
    let (status, answer) = notify(&router_renewal, "app_play", &again).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer, json!({ "status": "processed" }));
    assert_eq!(events_of(&client, "cus_user1").await.len(), 1);
    assert_eq!(transaction_count(&client, "cus_user1").await, 1);

    // 3. A one-time purchase records NON_RENEWING_PURCHASE and acknowledges the non-consumable.
    fake.set_product("lifetime_unlock", "tok_l2", product("GPA.L2", t0()));
    let one_time = envelope(
        note_one_time(1, "tok_l2", "lifetime_unlock"),
        "m-one-1",
        t0(),
    );
    let (status, answer) = notify(&router_t0, "app_play", &one_time).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer, json!({ "status": "processed" }));
    assert!(
        fake.acks()
            .contains(&"product:lifetime_unlock:tok_l2".to_owned())
    );
    let purchased = client
        .query_one(
            "select ns.customer_id, ns.is_consumable, c.original_app_user_id \
             from non_subscriptions ns join customers c on c.id = ns.customer_id \
             where ns.project_id = $1 and ns.store_transaction_id = 'GPA.L2'",
            &[&PROJECT],
        )
        .await
        .expect("the one-time purchase");
    assert!(!purchased.get::<_, bool>("is_consumable"));
    assert!(
        purchased
            .get::<_, String>("original_app_user_id")
            .starts_with("$RCAnonymousID:")
    );
    let one_time_customer: String = purchased.get("customer_id");
    assert_eq!(
        event_types(&client, &one_time_customer).await,
        ["NON_RENEWING_PURCHASE"]
    );

    // A voided one-time purchase refunds the seeded purchase.
    let refund_at = at(1);
    let voided_one = envelope(
        note_voided("tok_life", "GPA.L1", 2, 1),
        "m-one-refund",
        refund_at,
    );
    let router_refund = router(&url, refund_at, &fake, None);
    let (status, answer) = notify(&router_refund, "app_play", &voided_one).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer, json!({ "status": "processed" }));
    let refunded = client
        .query_one(
            "select refunded_at from non_subscriptions where store_transaction_id = 'GPA.L1'",
            &[],
        )
        .await
        .expect("the refunded one-time purchase");
    assert_eq!(
        refunded.get::<_, Option<DateTime<Utc>>>("refunded_at"),
        Some(refund_at)
    );
    let events = events_of(&client, "cus_lifer").await;
    let last = events.last().expect("the one-time refund event");
    assert_eq!(last["type"], "CANCELLATION");
    assert_eq!(last["price_in_purchased_currency"], json!(-49.99));

    // 4. A voided subscription refunds the current period; SUBSCRIPTION_REVOKED adds nothing.
    let refund_at = at(32);
    let mut expired = subscription(renewed_order, t0(), at(60), true);
    expired["subscriptionState"] = json!("SUBSCRIPTION_STATE_EXPIRED");
    fake.set_subscription("tok_pro_1", expired);
    let voided = envelope(
        note_voided("tok_pro_1", renewed_order, 1, 1),
        "m-refund-1",
        refund_at,
    );
    let router_refund = router(&url, refund_at, &fake, None);
    let (status, answer) = notify(&router_refund, "app_play", &voided).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer, json!({ "status": "processed" }));
    let cancellation = events_of(&client, "cus_user1")
        .await
        .into_iter()
        .find(|event| event["type"] == "CANCELLATION")
        .expect("a cancellation event");
    assert_eq!(cancellation["cancel_reason"], "CUSTOMER_SUPPORT");
    assert_eq!(cancellation["price_in_purchased_currency"], json!(-9.99));
    let row = client
        .query_one(
            "select refunded_at, expires_date from subscriptions where store_key = 'tok_pro_1'",
            &[],
        )
        .await
        .expect("the refunded chain");
    assert_eq!(
        row.get::<_, Option<DateTime<Utc>>>("refunded_at"),
        Some(refund_at)
    );
    assert!(
        row.get::<_, Option<DateTime<Utc>>>("expires_date")
            .is_some_and(|expires| expires <= refund_at)
    );
    let refund_ledger = client
        .query_one(
            "select count(*) from transactions where customer_id = 'cus_user1' and kind = 'refund'",
            &[],
        )
        .await
        .expect("refund ledger")
        .get::<_, i64>(0);
    assert_eq!(refund_ledger, 1);
    let revoked = envelope(note_subscription(12, "tok_pro_1"), "m-revoked", refund_at);
    let (status, _) = notify(&router_refund, "app_play", &revoked).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        events_of(&client, "cus_user1")
            .await
            .iter()
            .filter(|event| event["type"] == "CANCELLATION")
            .count(),
        1
    );

    // 5. An unknown purchase is not created without tracking, and becomes anonymous with it.
    fake.set_subscription("tok_new", subscription("GPA.N", t0(), at(30), false));
    let last_notrack = last_notification(&client, "app_notrack").await;
    let (status, answer) = notify(
        &router_t0,
        "app_notrack",
        &envelope(note_subscription(4, "tok_new"), "m-new-1", t0()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer, json!({ "status": "unknown_purchase" }));
    assert_eq!(
        last_notification(&client, "app_notrack").await,
        last_notrack
    );
    assert_eq!(
        client
            .query_one(
                "select count(*) from subscriptions where store_key = 'tok_new'",
                &[],
            )
            .await
            .expect("count")
            .get::<_, i64>(0),
        0
    );
    assert!(fake.acks().contains(&"subscription:pro:tok_new".to_owned()));
    let (status, answer) = notify(
        &router_t0,
        "app_play",
        &envelope(note_subscription(4, "tok_new"), "m-new-2", t0()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer, json!({ "status": "processed" }));
    let tracked = client
        .query_one(
            "select s.customer_id, c.original_app_user_id from subscriptions s \
             join customers c on c.id = s.customer_id \
             where s.project_id = $1 and s.store_key = 'tok_new'",
            &[&PROJECT],
        )
        .await
        .expect("the tracked purchase");
    assert!(
        tracked
            .get::<_, String>("original_app_user_id")
            .starts_with("$RCAnonymousID:")
    );
    let tracked_customer: String = tracked.get("customer_id");

    // 6. A scheduled pause reads the v1 subscription for the resume time, stores it and records one
    // SUBSCRIPTION_PAUSED with `auto_resume_at_ms` (`packages/core/src/events.ts`).
    let resume = at(45);
    fake.set_v1(
        "tok_new",
        json!({ "autoResumeTimeMillis": resume.timestamp_millis().to_string() }),
    );
    let pause_at = at(2);
    let router_pause = router(&url, pause_at, &fake, None);
    let (status, answer) = notify(
        &router_pause,
        "app_play",
        &envelope(note_subscription(11, "tok_new"), "m-pause-1", pause_at),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer, json!({ "status": "processed" }));
    let row = client
        .query_one(
            "select auto_resume_date from subscriptions where store_key = 'tok_new'",
            &[],
        )
        .await
        .expect("the paused chain");
    assert_eq!(
        row.get::<_, Option<DateTime<Utc>>>("auto_resume_date"),
        Some(resume)
    );
    let paused: Vec<Value> = events_of(&client, &tracked_customer)
        .await
        .into_iter()
        .filter(|event| event["type"] == "SUBSCRIPTION_PAUSED")
        .collect();
    assert_eq!(paused.len(), 1, "{paused:?}");
    assert_eq!(
        paused[0]["auto_resume_at_ms"],
        json!(resume.timestamp_millis())
    );

    // 7. A Google outage is a 500 with the retry body; the redelivery is processed.
    let outage_sub = subscription("GPA.1000-0000-0000-00001..1", t0(), at(90), true);
    fake.set_subscription("tok_pro_1", outage_sub);
    fake.outage(true);
    let outage = envelope(note_subscription(2, "tok_pro_1"), "m-out-1", at(60));
    let router_outage = router(&url, at(60), &fake, None);
    let (status, answer) = notify(&router_outage, "app_play", &outage).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{answer}");
    assert_eq!(answer["code"], json!(7101));
    assert_eq!(answer["message"], "Temporary failure; Pub/Sub will retry.");
    let row = client
        .query_one(
            "select processed_at, error from store_notifications \
             where id like 'gpn_app_play_m-out-1%'",
            &[],
        )
        .await
        .expect("the failed row");
    assert_eq!(row.get::<_, Option<DateTime<Utc>>>("processed_at"), None);
    assert!(row.get::<_, Option<String>>("error").is_some());
    fake.outage(false);
    let (status, answer) = notify(&router_outage, "app_play", &outage).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer, json!({ "status": "processed" }));
    let row = client
        .query_one(
            "select processed_at, error from store_notifications \
             where id like 'gpn_app_play_m-out-1%'",
            &[],
        )
        .await
        .expect("the retried row");
    assert!(
        row.get::<_, Option<DateTime<Utc>>>("processed_at")
            .is_some()
    );
    assert_eq!(row.get::<_, Option<String>>("error"), None);

    // 7. A replacement notified before the device posts it is attached to the old chain's customer,
    // even on an app without `track_new_purchases`. (Ending the old chain with PRODUCT_CHANGE is
    // `an_upgrade_ends_the_linked_chain_with_product_change`.)
    let mut upgrade = subscription("GPA.UP", at(40), at(70), false);
    upgrade["linkedPurchaseToken"] = json!("tok_pro_1");
    upgrade["lineItems"][0]["productId"] = json!("premium");
    upgrade["lineItems"][0]["offerDetails"]["basePlanId"] = json!("monthly");
    fake.set_subscription("tok_up", upgrade);
    let upgrade_at = at(40);
    let router_upgrade = router(&url, upgrade_at, &fake, None);
    let (status, answer) = notify(
        &router_upgrade,
        "app_notrack",
        &envelope(
            json!({
                "subscriptionNotification": {
                    "version": "1.0", "notificationType": 4,
                    "purchaseToken": "tok_up", "subscriptionId": "premium"
                }
            }),
            "m-upgrade-1",
            upgrade_at,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer, json!({ "status": "processed" }));
    let upgrade_owner = client
        .query_one(
            "select customer_id from subscriptions where store_key = 'tok_up'",
            &[],
        )
        .await
        .expect("the replacement chain");
    assert_eq!(upgrade_owner.get::<_, String>("customer_id"), "cus_user1");

    // 8. Unknown app, non-Play app and a body that is not a Pub/Sub envelope.
    let (status, answer) = notify(&router_t0, "nope", "{}").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(answer["code"], json!(7259));
    assert_eq!(answer["message"], "No Google Play app with this id.");
    let (status, answer) = notify(&router_t0, "app_test", "{}").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(answer["message"], "No Google Play app with this id.");
    let (status, answer) = notify(&router_t0, "app_play", "nope").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        answer["message"],
        "Expected a Pub/Sub push body with a message."
    );
    let (status, _) = notify(&router_t0, "app_play", "{}").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // 8. Without push authentication, junk is acknowledged and kept as a rejected request.
    let before = notification_count(&client, "app_play", true).await;
    let (status, answer) =
        notify(&router_t0, "app_play", &raw_envelope("bm9wZQ", "m-junk-1")).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer, json!({ "status": "ignored" }));
    let (status, answer) = notify(
        &router_t0,
        "app_play",
        &envelope(
            json!({
                "packageName": "com.other.app",
                "subscriptionNotification": {
                    "version": "1.0", "notificationType": 2,
                    "purchaseToken": "tok_missing", "subscriptionId": "pro"
                }
            }),
            "m-junk-2",
            t0(),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer, json!({ "status": "ignored" }));
    let (status, answer) = notify(
        &router_t0,
        "app_play",
        &envelope(note_subscription(2, "tok_missing"), "m-junk-3", t0()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer, json!({ "status": "invalid_token" }));
    let rejected = client
        .query(
            "select id, error from store_notifications \
             where app_id = 'app_play' and rejected order by created_at desc, id desc limit 3",
            &[],
        )
        .await
        .expect("the rejected rows");
    assert_eq!(rejected.len(), 3);
    assert!(rejected.iter().all(|row| {
        row.get::<_, String>("id").contains("_rejected_")
            && row.get::<_, String>("error").starts_with("rejected: ")
    }));
    assert_eq!(
        notification_count(&client, "app_play", true).await,
        before + 3
    );
    // The message id the junk claimed never took a real message's id.
    assert_eq!(
        client
            .query_one(
                "select count(*) from store_notifications where id like 'gpn_app_play_m-junk-3%'",
                &[],
            )
            .await
            .expect("count")
            .get::<_, i64>(0),
        0
    );

    // 9. Rejected requests are capped at 30 per (app, IP) per window.
    let ip = [("cf-connecting-ip", "203.0.113.9")];
    for index in 0..30 {
        let (status, _, answer) = post(
            &router_t0,
            "/v1/notifications/google/app_burst",
            &ip,
            &raw_envelope("bm9wZQ", &format!("m-burst-{index}")),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(answer, json!({ "status": "ignored" }));
    }
    let (status, _, answer) = post(
        &router_t0,
        "/v1/notifications/google/app_burst",
        &ip,
        &raw_envelope("bm9wZQ", "m-burst-30"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer, json!({ "status": "ignored" }));
    let (status, _, _) = post(
        &router_t0,
        "/v1/notifications/google/app_burst",
        &[("cf-connecting-ip", "203.0.113.10")],
        &raw_envelope("bm9wZQ", "m-burst-other"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(notification_count(&client, "app_burst", true).await, 31);
    assert_eq!(last_notification(&client, "app_burst").await, None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn google_push_authentication_is_optional_and_google_signed() {
    let database = TestDatabase::start("").await;
    let url = database.url();
    let client = connect_ready(&url).await;
    client
        .batch_execute(SEED)
        .await
        .expect("apply the notification seed");
    drop(client);

    let fake = FakePlay::new();
    let (private, public) = rsa_keypair();
    let (other_private, _) = rsa_keypair();
    let jwks = Jwks {
        keys: vec![jwk(&public, "push-1")],
    };
    let source: Arc<dyn GoogleJwksSource> = Arc::new(FixedJwks(jwks));
    let router_t0 = router(&url, t0(), &fake, Some(source));
    let client = connect_ready(&url).await;
    let aud = "https://api.example.com/v1/notifications/google/app_oidc";
    let email = "pubsub@scanner.iam.gserviceaccount.com";
    let body = envelope(json!({ "testNotification": {} }), "m-oidc-ok", t0());

    // Missing token, a token for another audience and a token for another account are all 401,
    // and kept as rejected requests.
    let (status, answer) = notify(&router_t0, "app_oidc", &body).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{answer}");
    assert_eq!(answer["code"], json!(7224));
    for token in [
        push_token(&private, "https://wrong", email, t0()),
        push_token(&private, aud, "someone@else.com", t0()),
        // Correct claims, another signing key: the signature does not verify.
        push_token(&other_private, aud, email, t0()),
    ] {
        let (status, answer) = notify_with(
            &router_t0,
            "app_oidc",
            &[("authorization", &format!("Bearer {token}"))],
            &body,
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{answer}");
        assert_eq!(
            answer["message"],
            "The Pub/Sub push token is missing or invalid."
        );
    }
    assert_eq!(notification_count(&client, "app_oidc", true).await, 4);
    assert_eq!(last_notification(&client, "app_oidc").await, None);

    // Without a certificate source the route answers 503 (Pub/Sub retries), not 401.
    let without_certs = router(&url, t0(), &fake, None);
    let (status, answer) = notify(&without_certs, "app_oidc", &body).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{answer}");
    assert_eq!(answer["code"], json!(7101));
    assert_eq!(answer["message"], "Could not load Google's signing keys.");
    assert_eq!(notification_count(&client, "app_oidc", true).await, 4);

    // A valid Google token is accepted, and the row id carries no data hash.
    let token = push_token(&private, aud, email, t0());
    let (status, answer) = notify_with(
        &router_t0,
        "app_oidc",
        &[("authorization", &format!("Bearer {token}"))],
        &body,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer, json!({ "status": "processed" }));
    assert_eq!(last_notification(&client, "app_oidc").await, Some(t0()));
    let row = client
        .query_one(
            "select id, type, environment, processed_at, rejected \
             from store_notifications where app_id = 'app_oidc' and not rejected",
            &[],
        )
        .await
        .expect("the authenticated row");
    assert_eq!(row.get::<_, String>("id"), "gpn_app_oidc_m-oidc-ok");
    assert_eq!(row.get::<_, String>("type"), "TEST");
    assert_eq!(row.get::<_, Option<String>>("environment"), None);
    assert!(
        row.get::<_, Option<DateTime<Utc>>>("processed_at")
            .is_some()
    );
    assert!(!row.get::<_, bool>("rejected"));

    // An invalid purchase token under push authentication is final: a processed row with an error,
    // not a rejected request; its redelivery is a duplicate.
    let invalid = envelope(note_subscription(2, "tok_missing"), "m-auth-invalid", t0());
    let (status, answer) = notify_with(
        &router_t0,
        "app_oidc",
        &[("authorization", &format!("Bearer {token}"))],
        &invalid,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer, json!({ "status": "invalid_token" }));
    let row = client
        .query_one(
            "select rejected, processed_at, error from store_notifications \
             where id = 'gpn_app_oidc_m-auth-invalid'",
            &[],
        )
        .await
        .expect("the invalid-token row");
    assert!(!row.get::<_, bool>("rejected"));
    assert!(
        row.get::<_, Option<DateTime<Utc>>>("processed_at")
            .is_some()
    );
    assert!(
        row.get::<_, String>("error")
            .starts_with("invalid purchase token: ")
    );
    assert_eq!(last_notification(&client, "app_oidc").await, Some(t0()));
    let rows = notification_count(&client, "app_oidc", false).await;
    let (status, answer) = notify_with(
        &router_t0,
        "app_oidc",
        &[("authorization", &format!("Bearer {token}"))],
        &invalid,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer, json!({ "status": "duplicate" }));
    assert_eq!(notification_count(&client, "app_oidc", false).await, rows);
}

// ---- Forwarding (`apps.notification_forward_url`) -------------------------------------------------

/// `forward_status` of every `app_play` row, oldest first.
async fn forward_statuses(client: &Client) -> Vec<Option<i32>> {
    client
        .query(
            "select forward_status from store_notifications where app_id = 'app_play' \
             order by created_at, id",
            &[],
        )
        .await
        .expect("the notification rows")
        .into_iter()
        .map(|row| row.get("forward_status"))
        .collect()
}

/// The Google `forward()`: a message this delivery inserted is posted raw with
/// `content-type: application/json` and its answer recorded; a duplicate and a redelivery of a
/// failed message are not forwarded again. Like the TypeScript, it has no outbound guard.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn google_notifications_are_forwarded_once_per_message() {
    let database = TestDatabase::start("").await;
    let url = database.url();
    let client = connect_ready(&url).await;
    client
        .batch_execute(SEED)
        .await
        .expect("apply the notification seed");
    // A private address: the Google forward has no outbound guard, even on Cloud.
    set_forward_url(&client, "app_play", "https://10.1.2.3/google").await;
    let fake = FakePlay::new();
    let forward = FakeForward::answering(204);
    let router = fr_api::router_with_state(
        AppState::with_clock(&url, t0())
            .with_edition(fr_api::Edition::Cloud)
            .with_encryption_key(Some(SECRETS_KEY.to_owned()))
            .with_play_gateway(Arc::new(fake.clone()))
            .with_play_tokens(Arc::new(StaticToken))
            .with_export_transport(forward.clone()),
    );

    let body = envelope(
        json!({ "testNotification": { "version": "1.0" } }),
        "m-fwd-1",
        t0(),
    );
    let (status, answer) = notify(&router, "app_play", &body).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let requests = forward.requests();
    assert_eq!(requests.len(), 1, "{requests:?}");
    assert_eq!(requests[0].url, "https://10.1.2.3/google");
    assert_eq!(
        forward.follows(),
        vec![true],
        "the TypeScript fetch default follows redirects"
    );
    assert_eq!(requests[0].body, body);
    assert_eq!(
        requests[0].headers,
        vec![("content-type".to_owned(), "application/json".to_owned())]
    );
    assert_eq!(forward_statuses(&client).await, vec![Some(204)]);

    // Pub/Sub's redelivery of a processed message: a duplicate, not forwarded again.
    let (_, answer) = notify(&router, "app_play", &body).await;
    assert_eq!(answer, json!({ "status": "duplicate" }));
    assert_eq!(forward.requests().len(), 1);

    // A Google outage fails the message (500, Pub/Sub retries): it was forwarded on insert, and the
    // retry that processes it is not forwarded again.
    fake.set_subscription(
        "tok_fwd",
        subscription("GPA.1000-0000-0000-00009", t0(), at(30), true),
    );
    fake.outage(true);
    let renewal = envelope(note_subscription(2, "tok_fwd"), "m-fwd-2", t0());
    let (status, answer) = notify(&router, "app_play", &renewal).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{answer}");
    assert_eq!(forward.requests().len(), 2);
    assert_eq!(
        forward_header(&forward.requests()[1], "content-type"),
        Some("application/json")
    );
    fake.outage(false);
    let (status, answer) = notify(&router, "app_play", &renewal).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(
        forward.requests().len(),
        2,
        "a retry is not forwarded again"
    );
    assert_eq!(forward_statuses(&client).await, vec![Some(204), Some(204)]);
}

/// `google.test.ts` "upgrade: the new token is its own chain (INITIAL_PURCHASE) and the linked old
/// chain gets PRODUCT_CHANGE and ends" and "a replacement notified before the device posts it is
/// attached to the old chain's customer": the new token's notification ends the replaced chain at
/// the switch with one PRODUCT_CHANGE for the old product (no `new_product_id`), and old-token
/// notifications and redeliveries add nothing (no CANCELLATION, no EXPIRATION, no second
/// PRODUCT_CHANGE).
#[tokio::test]
async fn an_upgrade_ends_the_linked_chain_with_product_change() {
    let database = TestDatabase::start("").await;
    let url = database.url();
    let client = connect_ready(&url).await;
    client
        .batch_execute(SEED)
        .await
        .expect("apply the notification seed");

    let fake = FakePlay::new();
    // The old token, as Google reports it once replaced: expired at the switch.
    let mut replaced = subscription("GPA.1000-0000-0000-00001", t0(), at(10), true);
    replaced["subscriptionState"] = json!("SUBSCRIPTION_STATE_EXPIRED");
    replaced["canceledStateContext"] = json!({ "replacementCancellation": {} });
    fake.set_subscription("tok_pro_1", replaced);
    let mut upgrade = subscription("GPA.2000-0000-0000-00002", at(10), at(40), true);
    upgrade["linkedPurchaseToken"] = json!("tok_pro_1");
    upgrade["lineItems"][0]["productId"] = json!("premium");
    fake.set_subscription("tok_premium", upgrade);

    let switch_at = at(10);
    let router_switch = router(&url, switch_at, &fake, None);
    let purchased = |message: &str| {
        envelope(
            json!({
                "subscriptionNotification": {
                    "version": "1.0", "notificationType": 4,
                    "purchaseToken": "tok_premium", "subscriptionId": "premium"
                }
            }),
            message,
            switch_at,
        )
    };
    let (status, answer) = notify(&router_switch, "app_play", &purchased("m-up-1")).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer, json!({ "status": "processed" }));

    // The new token is its own chain on the old chain's customer.
    let owner = client
        .query_one(
            "select customer_id from subscriptions where store_key = 'tok_premium'",
            &[],
        )
        .await
        .expect("the replacement chain");
    assert_eq!(owner.get::<_, String>("customer_id"), "cus_user1");
    let events = events_of(&client, "cus_user1").await;
    let changes: Vec<&Value> = events
        .iter()
        .filter(|event| event["type"] == json!("PRODUCT_CHANGE"))
        .collect();
    assert_eq!(changes.len(), 1, "{events:?}");
    let change = changes[0];
    assert_eq!(change["product_id"], json!("pro"));
    assert_eq!(
        change["original_transaction_id"],
        json!("GPA.1000-0000-0000-00001")
    );
    assert_eq!(change["transaction_id"], json!("GPA.1000-0000-0000-00001"));
    assert_eq!(
        change["expiration_at_ms"],
        json!(switch_at.timestamp_millis())
    );
    assert_eq!(change["app_user_id"], json!("user1"));
    assert_eq!(change["store"], json!("PLAY_STORE"));
    assert_eq!(change["app_id"], json!("app_play"));
    assert!(change.get("new_product_id").is_none(), "{change}");
    let initial: Vec<&Value> = events
        .iter()
        .filter(|event| event["type"] == json!("INITIAL_PURCHASE"))
        .collect();
    assert_eq!(initial.len(), 1);
    assert_eq!(initial[0]["product_id"], json!("premium"));

    // The old chain ends at the switch and renews into the new product; its EXPIRATION is
    // accounted for, so the expiration worker never reports one.
    let old = client
        .query_one(
            "select expires_date, auto_renew_product_id, expired_event_at, \
             grace_period_expires_date, billing_issues_detected_at \
             from subscriptions where store_key = 'tok_pro_1'",
            &[],
        )
        .await
        .expect("the replaced chain");
    assert_eq!(
        old.get::<_, Option<DateTime<Utc>>>("expires_date"),
        Some(switch_at)
    );
    assert_eq!(
        old.get::<_, Option<String>>("auto_renew_product_id")
            .as_deref(),
        Some("premium")
    );
    assert_eq!(
        old.get::<_, Option<DateTime<Utc>>>("expired_event_at"),
        Some(switch_at)
    );
    assert_eq!(
        old.get::<_, Option<DateTime<Utc>>>("grace_period_expires_date"),
        None
    );
    assert_eq!(
        old.get::<_, Option<DateTime<Utc>>>("billing_issues_detected_at"),
        None
    );

    // Old-token notifications and redeliveries add nothing.
    let later = at(11);
    let router_later = router(&url, later, &fake, None);
    let (status, answer) = notify(
        &router_later,
        "app_play",
        &envelope(note_subscription(13, "tok_pro_1"), "m-old-expired", later),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let (status, answer) = notify(&router_later, "app_play", &purchased("m-up-2")).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(
        event_types(&client, "cus_user1").await,
        vec!["INITIAL_PURCHASE", "PRODUCT_CHANGE"]
    );
}

// ---- Imported chains (`adoptImportedChain`) -----------------------------------------------------

/// The seeded chain as a migration import keys it before its purchase token is known
/// (`needs_token_refresh:<order id>`), like `importWithoutToken()` in `apps/server/test/import.test.ts`.
async fn import_without_token(client: &Client) {
    client
        .execute(
            "update subscriptions set store_key = 'needs_token_refresh:GPA.1000-0000-0000-00001' \
             where id = 'sub_user1'",
            &[],
        )
        .await
        .expect("key the chain by its order id");
}

async fn chain_keys(client: &Client) -> Vec<(String, Option<String>, String)> {
    client
        .query(
            "select store_key, store_transaction_id, customer_id from subscriptions \
             where project_id = $1 order by store_key",
            &[&PROJECT],
        )
        .await
        .expect("subscriptions")
        .iter()
        .map(|row| {
            (
                row.get("store_key"),
                row.get("store_transaction_id"),
                row.get("customer_id"),
            )
        })
        .collect()
}

/// "a renewal notification carrying the token renews the imported row (matched by the order id)".
#[tokio::test]
async fn a_renewal_notification_carrying_the_token_renews_the_imported_row() {
    let database = TestDatabase::start("").await;
    let url = database.url();
    let client = connect_ready(&url).await;
    client
        .batch_execute(SEED)
        .await
        .expect("apply the notification seed");
    import_without_token(&client).await;

    let fake = FakePlay::new();
    fake.set_subscription(
        "tok_real",
        subscription("GPA.1000-0000-0000-00001..0", t0(), at(60), true),
    );
    let now = at(30) + chrono::Duration::seconds(1);
    let router = router(&url, now, &fake, None);
    let (status, answer) = notify(
        &router,
        "app_play",
        &envelope(note_subscription(2, "tok_real"), "m-imported-renewal", now),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer, json!({ "status": "processed" }));
    assert_eq!(event_types(&client, "cus_user1").await, vec!["RENEWAL"]);
    assert_eq!(
        chain_keys(&client).await,
        vec![(
            "tok_real".to_owned(),
            Some("GPA.1000-0000-0000-00001..0".to_owned()),
            "cus_user1".to_owned()
        )]
    );
}

/// "an upgrade whose linkedPurchaseToken is the imported purchase keys the old row by that token
/// and ends it with PRODUCT_CHANGE".
#[tokio::test]
async fn an_upgrade_linked_to_an_imported_purchase_keys_the_old_row_and_ends_it() {
    let database = TestDatabase::start("").await;
    let url = database.url();
    let client = connect_ready(&url).await;
    client
        .batch_execute(SEED)
        .await
        .expect("apply the notification seed");
    import_without_token(&client).await;

    let fake = FakePlay::new();
    let mut replaced = subscription("GPA.1000-0000-0000-00001", t0(), at(10), true);
    replaced["subscriptionState"] = json!("SUBSCRIPTION_STATE_EXPIRED");
    replaced["canceledStateContext"] = json!({ "replacementCancellation": {} });
    fake.set_subscription("tok_old", replaced);
    let mut upgrade = subscription("GPA.9999-8888-7777-66666", at(1), at(31), true);
    upgrade["linkedPurchaseToken"] = json!("tok_old");
    upgrade["lineItems"][0]["productId"] = json!("premium");
    fake.set_subscription("tok_up", upgrade);

    let now = at(1);
    let router = router(&url, now, &fake, None);
    let (status, answer) = notify(
        &router,
        "app_play",
        &envelope(
            json!({
                "subscriptionNotification": {
                    "version": "1.0", "notificationType": 4,
                    "purchaseToken": "tok_up", "subscriptionId": "premium"
                }
            }),
            "m-imported-upgrade",
            now,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let keys = chain_keys(&client).await;
    assert_eq!(
        keys.iter().map(|key| key.0.as_str()).collect::<Vec<_>>(),
        ["tok_old", "tok_up"]
    );
    assert!(keys.iter().all(|key| key.2 == "cus_user1"), "{keys:?}");
    let mut events: Vec<(String, String)> = events_of(&client, "cus_user1")
        .await
        .iter()
        .map(|event| {
            (
                event["type"].as_str().unwrap_or_default().to_owned(),
                event["product_id"].as_str().unwrap_or_default().to_owned(),
            )
        })
        .collect();
    events.sort();
    assert_eq!(
        events,
        [
            ("INITIAL_PURCHASE".to_owned(), "premium".to_owned()),
            ("PRODUCT_CHANGE".to_owned(), "pro".to_owned())
        ]
    );
}
