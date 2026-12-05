//! `POST /v1/receipts` with a Google Play app's key against a real database, with a fake Play
//! Developer API and OAuth token source behind the injected seams.
//!
//! Mirrors `apps/server/test/google.test.ts` ("POST /v1/receipts with a Google Play purchase
//! token", and the receipt half of the upgrade case):
//! - a subscription is verified, acknowledged once, and gives the entitlement with its base plan;
//!   posting it again (a restore) neither acknowledges twice nor records a second purchase;
//! - a free-trial offer is a trial at a zero price, a license tester purchase is sandbox;
//! - an invalid or expired-too-long token is 400 `7103`;
//! - a Google outage or an OAuth failure is 503 `7101`, never 4xx;
//! - a missing service account and a refused one are 503 `7101`, say what to fix, and mark the
//!   app's credentials failing;
//! - a consumable is `should_consume` and not acknowledged, a non-consumable is acknowledged and
//!   unlocks for life;
//! - a product missing from the catalog is read as a subscription first, then as a one-time
//!   product;
//! - pending purchases are 503 (and a cancelled pending one 400);
//! - an upgrade posted by the device ends the replaced chain now with one PRODUCT_CHANGE;
//! - a paused subscription's resume date is stored.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};

use axum::Router;
use axum::body::Body;
use chrono::{DateTime, Utc};
use fr_api::{AppState, PlayFuture, PlayGateway, PlayTokenError, PlayTokenFuture, PlayTokenSource};
use fr_db::{Client, Executor};
use fr_stores::google::api::{PlayRequest, PlayResponse, ProductPurchase, ServiceAccount};
use fr_test_support::{TestDb as Database, connect_ready};
use http::{Method, Request, StatusCode, header};
use serde_json::{Value, json};
use tower::ServiceExt;

/// 2026-09-01T12:00:00Z.
const T0: i64 = 1_788_264_000_000;
const DAY: i64 = 86_400_000;
const PROJECT: &str = "proj_play_rcpt";
const KEY: &str = "goog_rcpt_key";

const SEED: &str = include_str!("sqlite/google_receipts_seed.sql");

fn ms(value: i64) -> DateTime<Utc> {
    DateTime::from_timestamp_millis(value).expect("a valid timestamp")
}

fn at(days: i64) -> DateTime<Utc> {
    ms(T0 + days * DAY)
}

fn iso(value: DateTime<Utc>) -> String {
    value.format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

fn stamp(value: DateTime<Utc>) -> String {
    value.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()
}

// ---- The fake Play Developer API ---------------------------------------------------------------

#[derive(Default)]
struct FakeGoogle {
    subs: HashMap<String, Value>,
    products: HashMap<String, ProductPurchase>,
    acks: Vec<String>,
    calls: Vec<PlayRequest>,
    /// Answer every Play call with this status and reason.
    fail: Option<(u16, &'static str, &'static str)>,
}

#[derive(Clone, Default)]
struct FakePlay(Arc<Mutex<FakeGoogle>>);

impl FakePlay {
    fn lock(&self) -> MutexGuard<'_, FakeGoogle> {
        self.0.lock().expect("the fake Play mutex")
    }

    fn set_subscription(&self, token: &str, value: Value) {
        self.lock().subs.insert(token.to_owned(), value);
    }

    fn set_product(&self, sku: &str, token: &str, value: Value) {
        self.lock().products.insert(
            format!("{sku}|{token}"),
            serde_json::from_value(value).expect("a ProductPurchase"),
        );
    }

    fn fail(&self, failure: Option<(u16, &'static str, &'static str)>) {
        self.lock().fail = failure;
    }

    fn acks(&self) -> Vec<String> {
        self.lock().acks.clone()
    }

    /// The Play resource of each call (`subscriptionsv2`, `subscriptions`, `products`).
    fn resources(&self) -> Vec<String> {
        self.lock()
            .calls
            .iter()
            .filter_map(|call| {
                call.url
                    .split_once("/purchases/")
                    .and_then(|(_, rest)| rest.split('/').next())
                    .map(str::to_owned)
            })
            .collect()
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
            if let Some((status, message, reason)) = fake.fail {
                return Ok(google_error(status, message, reason));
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
                ["purchases", "subscriptionsv2", "tokens", "tok_gone"] => Ok(google_error(
                    410,
                    "The subscription purchase is no longer available for query because it has been expired for too long.",
                    "subscriptionPurchaseNoLongerAvailable",
                )),
                ["purchases", "subscriptionsv2", "tokens", token] => match fake.subs.get(*token) {
                    Some(subscription) => Ok(PlayResponse::json(200, subscription.to_string())),
                    None => Ok(google_error(
                        400,
                        "The purchase token is invalid.",
                        "invalid",
                    )),
                },
                [
                    "purchases",
                    "subscriptions",
                    subscription_id,
                    "tokens",
                    action,
                ] => match action.strip_suffix(":acknowledge") {
                    Some(token) => {
                        fake.acks
                            .push(format!("subscription:{subscription_id}:{token}"));
                        Ok(PlayResponse::empty(204))
                    }
                    None => Ok(google_error(404, "not found", "notFound")),
                },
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

/// A Play access token for every service account, or an OAuth failure.
struct Tokens {
    fail: bool,
    /// Google refuses the service account (`invalid_grant`).
    refuse: bool,
}

impl PlayTokenSource for Tokens {
    fn access_token<'a>(&'a self, _account: &'a ServiceAccount) -> PlayTokenFuture<'a> {
        let (fail, refuse) = (self.fail, self.refuse);
        Box::pin(async move {
            if refuse {
                Err(PlayTokenError::Credentials(
                    "Google rejected the service account assertion (invalid_grant: Invalid JWT Signature.; HTTP 400).".to_owned(),
                ))
            } else if fail {
                Err("the token endpoint answered 500".to_owned().into())
            } else {
                Ok("ya29.test-token".to_owned())
            }
        })
    }
}

// ---- Play fixtures -----------------------------------------------------------------------------

#[derive(Default)]
struct Sub {
    product: Option<&'static str>,
    start: i64,
    expiry: i64,
    order: &'static str,
    state: Option<&'static str>,
    ack: bool,
    test: bool,
    linked: Option<&'static str>,
    replaced: bool,
    offer_id: Option<&'static str>,
    offer_tags: Vec<&'static str>,
    price: Option<f64>,
    auto_resume: Option<i64>,
}

/// `sub()` in `google-helpers.ts`.
fn sub(o: Sub) -> Value {
    let price = o.price.unwrap_or(9.99);
    let mut value = json!({
        "kind": "androidpublisher#subscriptionPurchaseV2", "regionCode": "US",
        "startTime": stamp(ms(o.start)),
        "subscriptionState": o.state.unwrap_or("SUBSCRIPTION_STATE_ACTIVE"),
        "latestOrderId": o.order,
        "acknowledgementState": if o.ack { "ACKNOWLEDGEMENT_STATE_ACKNOWLEDGED" } else { "ACKNOWLEDGEMENT_STATE_PENDING" },
        "lineItems": [{
            "productId": o.product.unwrap_or("pro"), "expiryTime": stamp(ms(o.expiry)),
            "latestSuccessfulOrderId": o.order,
            "autoRenewingPlan": { "autoRenewEnabled": !o.replaced, "recurringPrice": {
                "currencyCode": "USD", "units": (price.floor() as i64).to_string(),
                "nanos": ((price % 1.0) * 1e9).round() as i64 } },
            "offerDetails": { "basePlanId": "monthly", "offerTags": o.offer_tags },
        }],
    });
    if let Some(offer_id) = o.offer_id {
        value["lineItems"][0]["offerDetails"]["offerId"] = json!(offer_id);
    }
    if o.test {
        value["testPurchase"] = json!({});
    }
    if let Some(linked) = o.linked {
        value["linkedPurchaseToken"] = json!(linked);
    }
    if o.replaced {
        value["canceledStateContext"] = json!({ "replacementCancellation": {} });
    }
    if let Some(resume) = o.auto_resume {
        value["pausedStateContext"] = json!({ "autoResumeTime": stamp(ms(resume)) });
    }
    value
}

fn pro(order: &'static str) -> Value {
    sub(Sub {
        start: T0,
        expiry: T0 + 30 * DAY,
        order,
        ..Sub::default()
    })
}

// ---- The harness -------------------------------------------------------------------------------

struct Harness {
    db: Database,
    fake: FakePlay,
    now: DateTime<Utc>,
    oauth_fails: bool,
    oauth_refused: bool,
}

impl Harness {
    async fn start() -> Self {
        Self {
            db: Database::start(SEED).await,
            fake: FakePlay::default(),
            now: ms(T0),
            oauth_fails: false,
            oauth_refused: false,
        }
    }

    fn router(&self) -> Router {
        fr_api::router_with_state(
            AppState::with_clock(self.db.url(), self.now)
                .with_play_gateway(Arc::new(self.fake.clone()))
                .with_play_tokens(Arc::new(Tokens {
                    fail: self.oauth_fails,
                    refuse: self.oauth_refused,
                })),
        )
    }

    async fn client(&self) -> Client {
        connect_ready(&self.db.url()).await
    }

    async fn receipt(&self, body: Value) -> (StatusCode, Value) {
        let response = self
            .router()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v1/receipts")
                    .header("authorization", format!("Bearer {KEY}"))
                    .header("x-platform", "android")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
            .await
            .unwrap();
        (status, serde_json::from_slice(&bytes).expect("JSON body"))
    }

    /// `buyPro`: the device posts the `pro` monthly purchase.
    async fn buy_pro(&self, app_user_id: &str, token: &str) -> (StatusCode, Value) {
        self.receipt(json!({
            "app_user_id": app_user_id, "fetch_token": token, "product_ids": ["pro"],
            "platform_product_ids": [{"product_id": "pro", "base_plan_id": "monthly"}],
            "price": 9.99, "currency": "USD",
        }))
        .await
    }

    async fn customer_info(&self, app_user_id: &str) -> Value {
        let response = self
            .router()
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri(format!("/v1/subscribers/{app_user_id}"))
                    .header("authorization", format!("Bearer {KEY}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
            .await
            .unwrap();
        serde_json::from_slice(&bytes).expect("JSON body")
    }

    /// The event payloads of one type, oldest first.
    async fn events(&self, kind: &str) -> Vec<Value> {
        self.client()
            .await
            .query(
                "select payload -> 'event' as event from events where project_id = $1 \
                 order by created_at, id",
                &[&PROJECT],
            )
            .await
            .expect("events")
            .iter()
            .map(|row| row.get::<_, Value>("event"))
            .filter(|event| event["type"] == json!(kind))
            .collect()
    }

    async fn credentials_status(&self) -> (Option<String>, Option<String>) {
        let row = self
            .client()
            .await
            .query_one(
                "select credentials_status, credentials_error from apps where id = 'app_play'",
                &[],
            )
            .await
            .expect("the app");
        (row.get(0), row.get(1))
    }
}

fn assert_answer(answer: &(StatusCode, Value), status: StatusCode, code: i64, contains: &str) {
    assert_eq!(answer.0, status, "{}", answer.1);
    assert_eq!(answer.1["code"], json!(code), "{}", answer.1);
    let message = answer.1["message"].as_str().unwrap_or_default();
    assert!(message.contains(contains), "{message:?} lacks {contains:?}");
}

// ---- Subscriptions -----------------------------------------------------------------------------

#[tokio::test]
async fn a_subscription_is_verified_acknowledged_once_and_unlocks_its_base_plan() {
    let h = Harness::start().await;
    h.fake
        .set_subscription("tok_pro_1", pro("GPA.1234-5678-9012-34567"));
    let (status, body) = h.buy_pro("user_a", "tok_pro_1").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let chain = &body["subscriber"]["subscriptions"]["pro"];
    assert_eq!(chain["store"], json!("play_store"), "{body}");
    assert_eq!(chain["product_plan_identifier"], json!("monthly"));
    assert_eq!(chain["period_type"], json!("normal"));
    assert_eq!(chain["is_sandbox"], json!(false));
    assert_eq!(chain["purchase_date"], json!("2026-09-01T12:00:00Z"));
    assert_eq!(chain["expires_date"], json!("2026-10-01T12:00:00Z"));
    assert_eq!(
        chain["store_transaction_id"],
        json!("GPA.1234-5678-9012-34567")
    );
    let entitlement = &body["subscriber"]["entitlements"]["pro"];
    assert_eq!(entitlement["product_identifier"], json!("pro"));
    assert_eq!(entitlement["product_plan_identifier"], json!("monthly"));
    assert_eq!(entitlement["expires_date"], json!("2026-10-01T12:00:00Z"));
    assert_eq!(
        body["purchased_products"]["pro"],
        json!({"should_consume": false})
    );
    assert_eq!(h.fake.acks(), vec!["subscription:pro:tok_pro_1"]);
    let initial = h.events("INITIAL_PURCHASE").await;
    assert_eq!(initial.len(), 1);
    let event = &initial[0];
    assert_eq!(event["product_id"], json!("pro"));
    assert_eq!(event["store"], json!("PLAY_STORE"));
    assert_eq!(event["period_type"], json!("NORMAL"));
    assert_eq!(event["price"], json!(9.99));
    assert_eq!(event["currency"], json!("USD"));
    assert_eq!(event["environment"], json!("PRODUCTION"));
    assert_eq!(event["transaction_id"], json!("GPA.1234-5678-9012-34567"));
    assert_eq!(
        event["original_transaction_id"],
        json!("GPA.1234-5678-9012-34567")
    );
    assert_eq!(event["country_code"], json!("US"));
    assert_eq!(event["entitlement_ids"], json!(["pro"]));

    // Posting again (a restore): Google now says acknowledged; nothing new is recorded.
    let mut acknowledged = pro("GPA.1234-5678-9012-34567");
    acknowledged["acknowledgementState"] = json!("ACKNOWLEDGEMENT_STATE_ACKNOWLEDGED");
    h.fake.set_subscription("tok_pro_1", acknowledged);
    let (status, _) = h.buy_pro("user_a", "tok_pro_1").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(h.fake.acks().len(), 1);
    assert_eq!(h.events("INITIAL_PURCHASE").await.len(), 1);
}

#[tokio::test]
async fn a_free_trial_is_a_trial_at_zero_and_a_license_tester_purchase_is_sandbox() {
    let h = Harness::start().await;
    h.fake.set_subscription(
        "tok_trial",
        sub(Sub {
            start: T0,
            expiry: T0 + 7 * DAY,
            order: "GPA.9",
            offer_id: Some("free-week"),
            offer_tags: vec!["freetrial"],
            test: true,
            ..Sub::default()
        }),
    );
    let (status, body) = h
        .receipt(json!({
            "app_user_id": "trial_user", "fetch_token": "tok_trial", "product_ids": ["pro"],
            "platform_product_ids": [{"product_id": "pro", "base_plan_id": "monthly", "offer_id": "free-week"}],
            "price": 9.99, "currency": "USD",
        }))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let chain = &body["subscriber"]["subscriptions"]["pro"];
    assert_eq!(chain["period_type"], json!("trial"), "{body}");
    assert_eq!(chain["is_sandbox"], json!(true));
    let events = h.events("INITIAL_PURCHASE").await;
    assert_eq!(events[0]["period_type"], json!("TRIAL"));
    assert_eq!(events[0]["price"], json!(0));
    assert_eq!(events[0]["environment"], json!("SANDBOX"));
}

#[tokio::test]
async fn invalid_or_expired_tokens_are_400_7103() {
    let h = Harness::start().await;
    assert_answer(
        &h.buy_pro("u", "tok_nope").await,
        StatusCode::BAD_REQUEST,
        7103,
        "The Google Play purchase token is not valid",
    );
    assert_answer(
        &h.buy_pro("u", "tok_gone").await,
        StatusCode::BAD_REQUEST,
        7103,
        "no longer available",
    );
    assert!(h.events("INITIAL_PURCHASE").await.is_empty());
}

#[tokio::test]
async fn outages_and_oauth_failures_are_503_7101() {
    let mut h = Harness::start().await;
    h.fake.fail(Some((503, "backend error", "backendError")));
    assert_answer(
        &h.buy_pro("u", "tok_x").await,
        StatusCode::SERVICE_UNAVAILABLE,
        7101,
        "There was a problem with Google Play",
    );
    h.fake.fail(None);
    h.oauth_fails = true;
    assert_answer(
        &h.buy_pro("u", "tok_x").await,
        StatusCode::SERVICE_UNAVAILABLE,
        7101,
        "Google OAuth failed",
    );
    // Neither is the app's credentials' fault.
    assert_eq!(h.credentials_status().await.0, None);
}

#[tokio::test]
async fn missing_or_refused_credentials_are_503_say_what_to_fix_and_mark_the_app_failing() {
    let h = Harness::start().await;
    h.client()
        .await
        .execute(
            "update apps set credentials = '{}' where id = 'app_play'",
            &[],
        )
        .await
        .expect("clear the credentials");
    let answer = h.buy_pro("u", "tok_x").await;
    assert_answer(
        &answer,
        StatusCode::SERVICE_UNAVAILABLE,
        7101,
        "service account",
    );
    let (status, error) = h.credentials_status().await;
    assert_eq!(status.as_deref(), Some("failing"));
    assert!(
        error
            .unwrap_or_default()
            .starts_with("Google Play credentials problem")
    );

    h.client()
        .await
        .execute(
            "update apps set credentials = $1, credentials_status = null, credentials_error = null \
             where id = 'app_play'",
            &[&json!({"service_account": {"client_email": "rd@scanner.iam.gserviceaccount.com", "private_key": "test-key"}})],
        )
        .await
        .expect("restore the credentials");
    h.fake.fail(Some((
        403,
        "The current user has insufficient permissions to perform the requested operation.",
        "permissionDenied",
    )));
    assert_answer(
        &h.buy_pro("u", "tok_x").await,
        StatusCode::SERVICE_UNAVAILABLE,
        7101,
        "Play Console",
    );
    assert_eq!(h.credentials_status().await.0.as_deref(), Some("failing"));
}

#[tokio::test]
async fn a_service_account_google_refuses_at_oauth_marks_the_app_failing() {
    let mut h = Harness::start().await;
    h.oauth_refused = true;
    assert_answer(
        &h.buy_pro("u", "tok_x").await,
        StatusCode::SERVICE_UNAVAILABLE,
        7101,
        "Google Play credentials problem: Google rejected the service account",
    );
    let (status, error) = h.credentials_status().await;
    assert_eq!(status.as_deref(), Some("failing"));
    assert!(error.unwrap_or_default().contains("invalid_grant"));
}

#[tokio::test]
async fn pending_purchases_are_503_and_a_cancelled_pending_one_is_400() {
    let h = Harness::start().await;
    h.fake.set_subscription(
        "tok_pending",
        sub(Sub {
            start: T0,
            expiry: T0 + 30 * DAY,
            order: "GPA.P",
            state: Some("SUBSCRIPTION_STATE_PENDING"),
            ..Sub::default()
        }),
    );
    h.fake.set_subscription(
        "tok_pending_cancelled",
        sub(Sub {
            start: T0,
            expiry: T0 + 30 * DAY,
            order: "GPA.PC",
            state: Some("SUBSCRIPTION_STATE_PENDING_PURCHASE_CANCELED"),
            ..Sub::default()
        }),
    );
    assert_answer(
        &h.buy_pro("u", "tok_pending").await,
        StatusCode::SERVICE_UNAVAILABLE,
        7101,
        "still pending payment",
    );
    assert_answer(
        &h.buy_pro("u", "tok_pending_cancelled").await,
        StatusCode::BAD_REQUEST,
        7103,
        "pending Google Play purchase was cancelled",
    );
    h.fake.set_product(
        "coins_100",
        "tok_coins_pending",
        json!({"purchaseTimeMillis": T0.to_string(), "purchaseState": 2, "orderId": "GPA.CP"}),
    );
    assert_answer(
        &h.receipt(json!({"app_user_id": "u", "fetch_token": "tok_coins_pending", "product_ids": ["coins_100"]}))
            .await,
        StatusCode::SERVICE_UNAVAILABLE,
        7101,
        "still pending payment",
    );
    assert!(h.fake.acks().is_empty());
}

// ---- One-time products -------------------------------------------------------------------------

#[tokio::test]
async fn a_consumable_is_consumed_by_the_device_and_never_acknowledged_here() {
    let h = Harness::start().await;
    h.fake.set_product(
        "coins_100",
        "tok_coins",
        json!({"purchaseTimeMillis": T0.to_string(), "purchaseState": 0, "consumptionState": 0,
               "orderId": "GPA.C1", "acknowledgementState": 0, "regionCode": "DE"}),
    );
    let (status, body) = h
        .receipt(json!({
            "app_user_id": "buyer", "fetch_token": "tok_coins", "product_ids": ["coins_100"],
            "platform_product_ids": [{"product_id": "coins_100"}], "price": 0.99, "currency": "EUR",
        }))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["purchased_products"]["coins_100"],
        json!({"should_consume": true})
    );
    let purchase = &body["subscriber"]["non_subscriptions"]["coins_100"][0];
    assert_eq!(purchase["store"], json!("play_store"), "{body}");
    assert_eq!(purchase["store_transaction_id"], json!("GPA.C1"));
    assert!(h.fake.acks().is_empty());
    assert_eq!(h.events("NON_RENEWING_PURCHASE").await.len(), 1);
}

#[tokio::test]
async fn a_non_consumable_is_acknowledged_and_unlocks_for_life() {
    let h = Harness::start().await;
    h.fake.set_product(
        "lifetime_unlock",
        "tok_life",
        json!({"purchaseTimeMillis": T0.to_string(), "purchaseState": 0, "orderId": "GPA.L1",
               "acknowledgementState": 0, "purchaseType": 0}),
    );
    let (status, body) = h
        .receipt(json!({
            "app_user_id": "lifer", "fetch_token": "tok_life", "product_ids": ["lifetime_unlock"],
            "platform_product_ids": [{"product_id": "lifetime_unlock"}], "price": 49.99, "currency": "USD",
        }))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["purchased_products"]["lifetime_unlock"],
        json!({"should_consume": false})
    );
    let entitlement = &body["subscriber"]["entitlements"]["pro"];
    assert_eq!(entitlement["product_identifier"], json!("lifetime_unlock"));
    assert_eq!(entitlement["expires_date"], Value::Null);
    assert_eq!(
        body["subscriber"]["non_subscriptions"]["lifetime_unlock"][0]["is_sandbox"],
        json!(true)
    );
    assert_eq!(h.fake.acks(), vec!["product:lifetime_unlock:tok_life"]);
}

#[tokio::test]
async fn a_product_missing_from_the_catalog_is_tried_as_a_subscription_then_as_a_product() {
    let h = Harness::start().await;
    h.fake.set_product(
        "gems_unknown",
        "tok_gems",
        json!({"purchaseTimeMillis": T0.to_string(), "purchaseState": 0, "orderId": "GPA.G1",
               "acknowledgementState": 1}),
    );
    let (status, body) = h
        .receipt(json!({
            "app_user_id": "g", "fetch_token": "tok_gems", "product_ids": ["gems_unknown"],
            "platform_product_ids": [{"product_id": "gems_unknown"}],
        }))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["subscriber"]["non_subscriptions"]["gems_unknown"]
            .as_array()
            .map(Vec::len),
        Some(1),
        "{body}"
    );
    assert_eq!(h.fake.resources(), vec!["subscriptionsv2", "products"]);
}

// ---- Replacements and Google-only fields -------------------------------------------------------

#[tokio::test]
async fn an_upgrade_posted_by_the_device_ends_the_old_chain_with_product_change() {
    let mut h = Harness::start().await;
    h.fake
        .set_subscription("tok_pro_1", pro("GPA.1000-0000-0000-00001"));
    assert_eq!(h.buy_pro("user_a", "tok_pro_1").await.0, StatusCode::OK);

    h.now = at(10);
    h.fake.set_subscription(
        "tok_premium",
        sub(Sub {
            product: Some("premium"),
            start: T0 + 10 * DAY,
            expiry: T0 + 40 * DAY,
            order: "GPA.2000-0000-0000-00002",
            linked: Some("tok_pro_1"),
            price: Some(19.99),
            ..Sub::default()
        }),
    );
    h.fake.set_subscription(
        "tok_pro_1",
        sub(Sub {
            start: T0,
            expiry: T0 + 10 * DAY,
            order: "GPA.1000-0000-0000-00001",
            state: Some("SUBSCRIPTION_STATE_EXPIRED"),
            replaced: true,
            ack: true,
            ..Sub::default()
        }),
    );
    let (status, body) = h
        .receipt(json!({
            "app_user_id": "user_a", "fetch_token": "tok_premium", "product_ids": ["premium"],
            "platform_product_ids": [{"product_id": "premium", "base_plan_id": "monthly"}],
            "price": 19.99, "currency": "USD",
        }))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let initial: Vec<Value> = h
        .events("INITIAL_PURCHASE")
        .await
        .iter()
        .map(|event| event["product_id"].clone())
        .collect();
    assert_eq!(initial, vec![json!("pro"), json!("premium")]);
    let changes = h.events("PRODUCT_CHANGE").await;
    assert_eq!(changes.len(), 1, "{changes:?}");
    assert_eq!(changes[0]["product_id"], json!("pro"));
    assert_eq!(
        changes[0]["original_transaction_id"],
        json!("GPA.1000-0000-0000-00001")
    );
    assert_eq!(changes[0]["expiration_at_ms"], json!(T0 + 10 * DAY));
    assert_eq!(changes[0]["app_user_id"], json!("user_a"));
    assert!(changes[0].get("new_product_id").is_none_or(Value::is_null));

    let info = h.customer_info("user_a").await;
    assert_eq!(
        info["subscriber"]["subscriptions"]["pro"]["expires_date"],
        json!(iso(at(10)))
    );
    let entitlement = &info["subscriber"]["entitlements"]["pro"];
    assert_eq!(entitlement["product_identifier"], json!("premium"));
    assert_eq!(entitlement["product_plan_identifier"], json!("monthly"));
    assert!(h.events("CANCELLATION").await.is_empty());
}

#[tokio::test]
async fn a_paused_subscription_stores_its_resume_date_and_has_no_access() {
    let h = Harness::start().await;
    let resume = T0 + 45 * DAY;
    h.fake.set_subscription(
        "tok_paused",
        sub(Sub {
            start: T0,
            expiry: T0 + 30 * DAY,
            order: "GPA.R1",
            state: Some("SUBSCRIPTION_STATE_PAUSED"),
            ack: true,
            auto_resume: Some(resume),
            ..Sub::default()
        }),
    );
    let (status, body) = h.buy_pro("pauser", "tok_paused").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let row = h
        .client()
        .await
        .query_one(
            "select auto_resume_date from subscriptions where store_key = 'tok_paused'",
            &[],
        )
        .await
        .expect("the chain");
    let stored: Option<DateTime<Utc>> = row.get(0);
    assert_eq!(stored, Some(ms(resume)));
    assert_eq!(
        body["subscriber"]["entitlements"]["pro"]["expires_date"],
        json!(iso(ms(T0)))
    );
}
