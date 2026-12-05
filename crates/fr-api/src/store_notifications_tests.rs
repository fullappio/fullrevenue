//! Amazon SNS and Samsung ISN notifications against the test database, with fake transports.
//!
//! What it proves:
//! - a signed SNS `SubscriptionConfirmation` fetches `SubscribeURL`, answers `confirmed` and moves
//!   `apps.last_notification_at`;
//! - a signed SNS `Notification` re-reads the receipt from RVS, applies the purchase through the
//!   receipt pipeline and records type/subtype/`processed_at`; the same `MessageId` is a
//!   `duplicate` that applies nothing again; a later RVS 410 refunds the purchase; the signing
//!   certificate is fetched once and reused;
//! - a tampered SNS body is a 400 rejected request that never touches the app's notification
//!   status; an unknown app is 404;
//! - a signed Samsung JWT re-reads the item and applies it (`verified: true`), a refund cancels it,
//!   a replayed JWT is a `duplicate`, and a tampered payload keeps its signature invalid (400,
//!   rejected);
//! - Amazon refusing the shared key (RVS 496) and Samsung refusing the service account are 500s
//!   that also mark `apps.credentials_status` as `failing` with the store's message;
//! - with `apps.notification_forward_url` set, a newly inserted Amazon or Samsung notification is
//!   forwarded raw with the store's headers and its answer recorded as `forward_status`; a
//!   duplicate, a retry of a failed row and a rejected request are not forwarded; on Cloud a private
//!   forward URL is recorded as 0 without a request.

use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::Body;
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use chrono::{DateTime, Utc};
use http::{Method, Request, StatusCode, header};
use rsa::pkcs1v15::SigningKey;
use rsa::pkcs8::EncodePublicKey;
use rsa::signature::{SignatureEncoding, Signer};
use rsa::{RsaPrivateKey, RsaPublicKey};
use serde_json::{Value, json};
use sha2::Sha256;
use tower::ServiceExt;

use crate::AppState;
use crate::apple_client::{AppleFuture, AppleGateway};
use crate::state::amazon_client::{AmazonFuture, AmazonGateway};
use crate::state::galaxy_client::{GalaxyFuture, GalaxyGateway};
use fr_db::Executor;
use fr_stores::amazon::api::{RvsRequest, RvsResponse};
use fr_stores::amazon::sns::{SnsMessage, string_to_sign};
use fr_stores::apple::api::{AppleRequest, AppleResponse};
use fr_stores::galaxy::api::{GalaxyRequest, GalaxyResponse};
use fr_test_support::{TestDb, connect_ready};

const PROJECT: &str = "proj_push";
const TOPIC: &str = "arn:aws:sns:us-east-1:123456789012:fullrevenue";
const CERT_URL: &str = "https://sns.us-east-1.amazonaws.com/SimpleNotificationService-abc.pem";
const CERT_PEM: &str = include_str!("../tests/assets/sns-test-cert.pem");
const CERT_KEY: &str = include_str!("../tests/assets/sns-test-key.pem");

/// 2027-01-05T12:00:00Z: after the fixture certificate's `notBefore` (2026-12-02) and before
/// `notAfter` (2046), so the fixed clock stays inside its validity.
const NOW: &str = "2027-01-05T12:00:00Z";

fn ts(value: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(value)
        .unwrap_or_else(|error| panic!("{value}: {error}"))
        .with_timezone(&Utc)
}

fn now() -> DateTime<Utc> {
    ts(NOW)
}

// ---- Fakes ------------------------------------------------------------------------------------

/// The outbound GET seam (SNS certificate and `SubscribeURL`).
#[derive(Default)]
struct HttpFake {
    requests: Mutex<Vec<String>>,
}

impl AppleGateway for HttpFake {
    fn send<'a>(&'a self, request: AppleRequest) -> AppleFuture<'a> {
        self.requests.lock().unwrap().push(request.url.clone());
        let body = if request.url.contains("ConfirmSubscription") {
            "ok".to_owned()
        } else {
            CERT_PEM.to_owned()
        };
        Box::pin(async move {
            Ok(AppleResponse {
                status: 200,
                body,
                retry_after: None,
            })
        })
    }
}

#[derive(Default)]
struct AmazonFake {
    answers: Mutex<Vec<(u16, String)>>,
    requests: Mutex<Vec<RvsRequest>>,
}

impl AmazonFake {
    fn with_answers(answers: &[(u16, Value)]) -> Arc<Self> {
        Arc::new(Self {
            answers: Mutex::new(
                answers
                    .iter()
                    .map(|(status, body)| (*status, body.to_string()))
                    .collect(),
            ),
            requests: Mutex::new(Vec::new()),
        })
    }
}

impl AmazonGateway for AmazonFake {
    fn send<'a>(&'a self, request: RvsRequest) -> AmazonFuture<'a> {
        self.requests.lock().unwrap().push(request);
        let next = self.answers.lock().unwrap().remove(0);
        Box::pin(async move {
            Ok(RvsResponse {
                status: next.0,
                body: next.1,
            })
        })
    }
}

#[derive(Default)]
struct GalaxyFake {
    receipt: Mutex<Value>,
    subscription: Mutex<Value>,
    requests: Mutex<Vec<GalaxyRequest>>,
    /// When set, Samsung refuses the service account (the access-token call answers 401).
    refuse_token: Mutex<bool>,
}

impl GalaxyFake {
    fn new(receipt: Value, subscription: Value) -> Arc<Self> {
        Arc::new(Self {
            receipt: Mutex::new(receipt),
            subscription: Mutex::new(subscription),
            requests: Mutex::new(Vec::new()),
            refuse_token: Mutex::new(false),
        })
    }

    fn set_receipt(&self, receipt: Value) {
        *self.receipt.lock().unwrap() = receipt;
    }
}

impl GalaxyGateway for GalaxyFake {
    fn send<'a>(&'a self, request: GalaxyRequest) -> GalaxyFuture<'a> {
        if request.url.contains("/auth/accessToken") && *self.refuse_token.lock().unwrap() {
            self.requests.lock().unwrap().push(request);
            return Box::pin(async move {
                Ok(GalaxyResponse {
                    status: 401,
                    body: json!({"code": "AUTH", "message": "invalid service account"}).to_string(),
                })
            });
        }
        let answer = if request.url.contains("/auth/accessToken") {
            json!({"ok": true, "createdItem": {"accessToken": "galaxy-token"}})
        } else if request.url.contains("/purchases/subscriptions/") {
            self.subscription.lock().unwrap().clone()
        } else {
            self.receipt.lock().unwrap().clone()
        };
        self.requests.lock().unwrap().push(request);
        Box::pin(async move {
            Ok(GalaxyResponse {
                status: 200,
                body: answer.to_string(),
            })
        })
    }
}

/// The forward URL behind the deployment's outbound transport: records each request, answers 200.
#[derive(Default)]
struct ForwardFake {
    requests: Mutex<Vec<crate::HttpRequest>>,
}

impl crate::webhook_delivery::ExportTransport for ForwardFake {
    fn send<'a>(
        &'a self,
        request: crate::HttpRequest,
    ) -> crate::webhook_delivery::ExportFuture<'a> {
        self.requests.lock().unwrap().push(request);
        Box::pin(async move {
            Ok(crate::HttpResponse {
                status: 200,
                body: String::new(),
                ms: 1,
            })
        })
    }
}

impl ForwardFake {
    fn requests(&self) -> Vec<crate::HttpRequest> {
        self.requests.lock().unwrap().clone()
    }
}

// ---- SNS signing -----------------------------------------------------------------------------

fn sns_key() -> RsaPrivateKey {
    rsa::pkcs8::DecodePrivateKey::from_pkcs8_pem(CERT_KEY).expect("the fixture SNS key")
}

fn sns_signed(kind: &str, message_id: &str, message: &str) -> SnsMessage {
    let mut envelope = SnsMessage {
        kind: kind.to_owned(),
        message_id: message_id.to_owned(),
        topic_arn: TOPIC.to_owned(),
        message: message.to_owned(),
        timestamp: "2027-01-05T12:00:00.000Z".to_owned(),
        signature_version: "2".to_owned(),
        signature: String::new(),
        signing_cert_url: CERT_URL.to_owned(),
        subject: None,
        token: Some("token-1".to_owned()),
        subscribe_url: Some(
            "https://sns.us-east-1.amazonaws.com/?Action=ConfirmSubscription&Token=token-1"
                .to_owned(),
        ),
        unsubscribe_url: None,
    };
    if kind == "Notification" {
        envelope.subscribe_url = None;
    }
    let signed = string_to_sign(&envelope);
    let signature = SigningKey::<Sha256>::new(sns_key()).sign(signed.as_bytes());
    envelope.signature = STANDARD.encode(signature.to_vec());
    envelope
}

fn sns_body(envelope: &SnsMessage) -> String {
    serde_json::to_string(envelope).expect("an SNS body")
}

// ---- Samsung signing -------------------------------------------------------------------------

fn galaxy_key() -> RsaPrivateKey {
    RsaPrivateKey::new(&mut rand::thread_rng(), 2048).expect("an RSA key")
}

fn galaxy_public_pem(key: &RsaPrivateKey) -> String {
    RsaPublicKey::from(key)
        .to_public_key_pem(rsa::pkcs8::LineEnding::LF)
        .expect("a public key PEM")
}

fn galaxy_jwt(key: &RsaPrivateKey, event: &str, data: Value) -> String {
    let header =
        URL_SAFE_NO_PAD.encode(serde_json::to_vec(&json!({"alg":"RS256","typ":"JWT"})).unwrap());
    let claims = json!({
        "iss": "iap.samsungapps.com",
        "sub": event,
        "aud": ["com.example.galaxy"],
        "iat": now().timestamp(),
        "nbf": now().timestamp(),
        "version": "2.0",
        "data": data,
    });
    let payload = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&claims).unwrap());
    let signed = format!("{header}.{payload}");
    let signature = SigningKey::<Sha256>::new(key.clone()).sign(signed.as_bytes());
    format!("{signed}.{}", URL_SAFE_NO_PAD.encode(signature.to_vec()))
}

// ---- Seed ------------------------------------------------------------------------------------

async fn seed(client: &fr_db::Client, galaxy_key: &RsaPrivateKey) {
    client
        .execute(
            "insert into projects (id, name) values ($1, $2)",
            &[&PROJECT, &"Push notifications"],
        )
        .await
        .expect("insert project");
    for (id, app_type, bundle, credentials) in [
        (
            "app_amazon",
            "amazon",
            "com.example.amazon",
            json!({
                "shared_secret": "amzn-shared-secret",
                "sns_topic_arn": TOPIC,
                "track_new_purchases": true,
            }),
        ),
        (
            "app_galaxy",
            "galaxy",
            "com.example.galaxy",
            json!({
                "galaxy_service_account_id": "sa-push",
                "galaxy_service_account_private_key": galaxy_public_private_key(galaxy_key),
                "galaxy_iap_public_key": galaxy_public_pem(galaxy_key),
                "track_new_purchases": true,
            }),
        ),
        ("app_other", "test_store", "com.example.other", json!({})),
    ] {
        client
            .execute(
                "insert into apps (id, project_id, name, type, bundle_id, public_key, credentials) \
                 values ($1, $2, $3, $4, $5, $6, $7)",
                &[
                    &id,
                    &PROJECT,
                    &id,
                    &app_type,
                    &bundle,
                    &format!("{id}_key"),
                    &credentials,
                ],
            )
            .await
            .expect("insert app");
    }
    for (id, app, store_id, product_type, duration) in [
        (
            "prod_amzn_sub",
            "app_amazon",
            "amzn.sub.monthly",
            "subscription",
            Some("P1M"),
        ),
        (
            "prod_amzn_coins",
            "app_amazon",
            "amzn.coins",
            "consumable",
            None,
        ),
        (
            "prod_galaxy_sub",
            "app_galaxy",
            "galaxy.sub.monthly",
            "subscription",
            Some("P1M"),
        ),
        (
            "prod_galaxy_coins",
            "app_galaxy",
            "galaxy.coins",
            "consumable",
            None,
        ),
    ] {
        client
            .execute(
                "insert into products (id, project_id, app_id, store_identifier, type, duration) \
                 values ($1, $2, $3, $4, $5, $6)",
                &[&id, &PROJECT, &app, &store_id, &product_type, &duration],
            )
            .await
            .expect("insert product");
    }
}

/// The service-account private key Samsung signs assertions with (a throwaway RSA key PEM).
fn galaxy_public_private_key(key: &RsaPrivateKey) -> String {
    use rsa::pkcs8::EncodePrivateKey;
    key.to_pkcs8_pem(rsa::pkcs8::LineEnding::LF)
        .expect("a private key PEM")
        .to_string()
}

// ---- HTTP helpers ----------------------------------------------------------------------------

async fn call(router: &Router, path: &str, body: &str) -> (StatusCode, Value) {
    let mut response = router
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(path)
                .header(header::CONTENT_TYPE, "text/plain")
                .body(Body::from(body.to_owned()))
                .unwrap(),
        )
        .await
        .unwrap();
    // The forwards queued for after the answer (`flushStoreForwards()`).
    for job in crate::deferred::take_deferred(&mut response) {
        job.await;
    }
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
        .await
        .unwrap();
    let body = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, body)
}

async fn count(client: &fr_db::Client, sql: &str) -> i64 {
    let row = client.query_one(sql, &[]).await.expect("a count");
    row.get("n")
}

// ---- Tests -----------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn amazon_subscription_confirmation_is_confirmed() {
    let database = TestDb::start("").await;
    let url = database.url();
    let key = galaxy_key();
    let client = connect_ready(&url).await;
    seed(&client, &key).await;
    drop(client);

    let http = Arc::new(HttpFake::default());
    let router = Router::new()
        .merge(crate::notifications::routes())
        .with_state(AppState::with_clock(&url, now()).with_apple_gateway(http.clone()));

    let body = sns_body(&sns_signed("SubscriptionConfirmation", "msg-confirm-1", ""));
    let (status, answer) = call(&router, "/v1/notifications/amazon/app_amazon", &body).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer, json!({"status": "confirmed"}));

    let client = connect_ready(&url).await;
    let row = client
        .query_one(
            "select processed_at, rejected from store_notifications where id = $1",
            &[&"amz_app_amazon_msg-confirm-1"],
        )
        .await
        .expect("the confirmation row");
    assert!(
        row.get::<_, Option<DateTime<Utc>>>("processed_at")
            .is_some()
    );
    assert!(!row.get::<_, bool>("rejected"));
    let app = client
        .query_one(
            "select last_notification_at from apps where id = 'app_amazon'",
            &[],
        )
        .await
        .unwrap();
    assert!(
        app.get::<_, Option<DateTime<Utc>>>("last_notification_at")
            .is_some()
    );
    // The certificate and the confirmation were fetched, in that order.
    let urls = http.requests.lock().unwrap().clone();
    assert_eq!(urls.len(), 2, "{urls:?}");
    assert!(urls[0].contains("SimpleNotificationService"));
    assert!(urls[1].contains("ConfirmSubscription"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn amazon_notification_applies_a_purchase_dedupes_and_refunds() {
    let database = TestDb::start("").await;
    let url = database.url();
    let key = galaxy_key();
    let client = connect_ready(&url).await;
    seed(&client, &key).await;
    drop(client);

    let purchase_ms = now().timestamp_millis();
    let amazon = AmazonFake::with_answers(&[
        (
            200,
            json!({
                "receiptId": "rcpt-new",
                "productId": "amzn.coins",
                "productType": "CONSUMABLE",
                "purchaseDate": purchase_ms,
            }),
        ),
        (410, json!({})),
    ]);
    let http = Arc::new(HttpFake::default());
    let router = Router::new()
        .merge(crate::notifications::routes())
        .with_state(
            AppState::with_clock(&url, now())
                .with_apple_gateway(http.clone())
                .with_amazon_gateway(amazon.clone()),
        );

    let notification = json!({
        "notificationType": "PURCHASED",
        "appUserId": "user_amzn",
        "receiptId": "rcpt-new",
        "appPackageName": "com.example.amazon",
        "timestamp": purchase_ms,
    });
    let body = sns_body(&sns_signed(
        "Notification",
        "msg-buy-1",
        &notification.to_string(),
    ));
    let (status, answer) = call(&router, "/v1/notifications/amazon/app_amazon", &body).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer, json!({"status": "processed"}));

    let client = connect_ready(&url).await;
    // The purchase was applied through the receipt pipeline.
    assert_eq!(
        count(&client, "select count(*) as n from non_subscriptions").await,
        1
    );
    let row = client
        .query_one(
            "select product_identifier, is_sandbox, refunded_at from non_subscriptions",
            &[],
        )
        .await
        .unwrap();
    assert_eq!(row.get::<_, String>("product_identifier"), "amzn.coins");
    assert!(!row.get::<_, bool>("is_sandbox"));
    assert!(row.get::<_, Option<DateTime<Utc>>>("refunded_at").is_none());
    // The notification row is classified and processed.
    let note = client
        .query_one(
            "select type, subtype, environment, processed_at from store_notifications \
             where id = 'amz_app_amazon_msg-buy-1'",
            &[],
        )
        .await
        .unwrap();
    assert_eq!(note.get::<_, String>("type"), "PURCHASED");
    assert_eq!(
        note.get::<_, Option<String>>("subtype").as_deref(),
        Some("rcpt-new")
    );
    assert_eq!(
        note.get::<_, Option<String>>("environment").as_deref(),
        Some("production")
    );
    assert!(
        note.get::<_, Option<DateTime<Utc>>>("processed_at")
            .is_some()
    );

    // The same MessageId is a duplicate and applies nothing again.
    let (status, answer) = call(&router, "/v1/notifications/amazon/app_amazon", &body).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer, json!({"status": "duplicate"}));
    assert_eq!(
        count(&client, "select count(*) as n from non_subscriptions").await,
        1
    );

    // RVS 410 refunds it under a new MessageId.
    let refund = json!({
        "notificationType": "CANCELED",
        "appUserId": "user_amzn",
        "receiptId": "rcpt-new",
    });
    let body = sns_body(&sns_signed(
        "Notification",
        "msg-refund-1",
        &refund.to_string(),
    ));
    let (status, answer) = call(&router, "/v1/notifications/amazon/app_amazon", &body).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer, json!({"status": "processed"}));
    let row = client
        .query_one("select refunded_at from non_subscriptions", &[])
        .await
        .unwrap();
    assert!(row.get::<_, Option<DateTime<Utc>>>("refunded_at").is_some());

    // The signing certificate that verified the first message is reused for the next ones (24 h).
    let certificate_fetches = http
        .requests
        .lock()
        .unwrap()
        .iter()
        .filter(|url| url.contains("SimpleNotificationService"))
        .count();
    assert_eq!(certificate_fetches, 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn amazon_tampered_and_unknown_app_are_rejected() {
    let database = TestDb::start("").await;
    let url = database.url();
    let key = galaxy_key();
    let client = connect_ready(&url).await;
    seed(&client, &key).await;
    drop(client);

    let http = Arc::new(HttpFake::default());
    let router = Router::new()
        .merge(crate::notifications::routes())
        .with_state(AppState::with_clock(&url, now()).with_apple_gateway(http.clone()));

    let mut envelope = sns_signed(
        "Notification",
        "msg-tampered",
        &json!({"notificationType": "PURCHASED", "receiptId": "rcpt-x"}).to_string(),
    );
    envelope.message = json!({"notificationType": "REFUNDED", "receiptId": "rcpt-x"}).to_string();
    let (status, answer) = call(
        &router,
        "/v1/notifications/amazon/app_amazon",
        &sns_body(&envelope),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
    assert_eq!(
        answer["message"],
        "The SNS signature does not match the message"
    );

    let client = connect_ready(&url).await;
    let rejected = client
        .query_one(
            "select rejected, error, processed_at from store_notifications \
             where rejected = true and store = 'amazon'",
            &[],
        )
        .await
        .expect("a rejected row");
    assert!(rejected.get::<_, bool>("rejected"));
    assert!(
        rejected
            .get::<_, Option<DateTime<Utc>>>("processed_at")
            .is_some()
    );
    assert!(
        rejected
            .get::<_, String>("error")
            .starts_with("rejected: The SNS signature does not match the message")
    );
    let app = client
        .query_one(
            "select last_notification_at from apps where id = 'app_amazon'",
            &[],
        )
        .await
        .unwrap();
    assert!(
        app.get::<_, Option<DateTime<Utc>>>("last_notification_at")
            .is_none()
    );

    let (status, answer) = call(
        &router,
        "/v1/notifications/amazon/app_missing",
        &sns_body(&sns_signed("Notification", "m", "{}")),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{answer}");
    assert_eq!(answer["message"], "No Amazon Appstore app with this id.");

    // A non-Amazon app is 404 too.
    let (status, _) = call(
        &router,
        "/v1/notifications/amazon/app_other",
        &sns_body(&sns_signed("Notification", "m2", "{}")),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn galaxy_purchase_refund_dedupe_and_tampering() {
    let database = TestDb::start("").await;
    let url = database.url();
    let key = galaxy_key();
    let client = connect_ready(&url).await;
    seed(&client, &key).await;
    drop(client);

    let galaxy = GalaxyFake::new(
        json!({
            "purchaseId": "gp-1",
            "orderId": "order-1",
            "packageName": "com.example.galaxy",
            "itemId": "galaxy.coins",
            "itemType": "Item",
            "purchaseDate": "2027-01-05 11:00:00",
            "paymentAmount": "4.99",
            "currencyCode": "USD",
            "status": "success",
            "mode": "PRODUCTION",
        }),
        json!({}),
    );
    let router = Router::new()
        .merge(crate::notifications::routes())
        .with_state(AppState::with_clock(&url, now()).with_galaxy_gateway(galaxy.clone()));

    let token = galaxy_jwt(&key, "ITEM_PURCHASED", json!({"purchaseId": "gp-1"}));
    let (status, answer) = call(&router, "/v1/notifications/galaxy/app_galaxy", &token).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer, json!({"status": "processed", "verified": true}));

    let client = connect_ready(&url).await;
    let row = client
        .query_one(
            "select product_identifier, store, refunded_at from non_subscriptions",
            &[],
        )
        .await
        .unwrap();
    assert_eq!(row.get::<_, String>("product_identifier"), "galaxy.coins");
    assert_eq!(row.get::<_, String>("store"), "galaxy");
    assert!(row.get::<_, Option<DateTime<Utc>>>("refunded_at").is_none());
    let note = client
        .query_one(
            "select type, subtype, processed_at from store_notifications \
             where store = 'galaxy' and rejected = false",
            &[],
        )
        .await
        .unwrap();
    assert_eq!(note.get::<_, String>("type"), "ITEM_PURCHASED");
    assert_eq!(
        note.get::<_, Option<String>>("subtype").as_deref(),
        Some("gp-1")
    );
    assert!(
        note.get::<_, Option<DateTime<Utc>>>("processed_at")
            .is_some()
    );
    let app = client
        .query_one(
            "select last_notification_at from apps where id = 'app_galaxy'",
            &[],
        )
        .await
        .unwrap();
    assert!(
        app.get::<_, Option<DateTime<Utc>>>("last_notification_at")
            .is_some()
    );

    // The same JWT is a duplicate.
    let (status, answer) = call(&router, "/v1/notifications/galaxy/app_galaxy", &token).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer, json!({"status": "duplicate"}));

    // The receipt now says cancel: an ITEM_REFUNDED refunds the purchase.
    galaxy.set_receipt(json!({
        "purchaseId": "gp-1",
        "orderId": "order-1",
        "packageName": "com.example.galaxy",
        "itemId": "galaxy.coins",
        "itemType": "Item",
        "purchaseDate": "2027-01-05 11:00:00",
        "paymentAmount": "4.99",
        "currencyCode": "USD",
        "status": "cancel",
        "cancelDate": "2027-01-05 11:30:00",
        "mode": "PRODUCTION",
    }));
    let token = galaxy_jwt(&key, "ITEM_REFUNDED", json!({"purchaseId": "gp-1"}));
    let (status, answer) = call(&router, "/v1/notifications/galaxy/app_galaxy", &token).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["status"], "processed");
    let row = client
        .query_one("select refunded_at from non_subscriptions", &[])
        .await
        .unwrap();
    assert!(row.get::<_, Option<DateTime<Utc>>>("refunded_at").is_some());

    // A tampered payload keeps the old signature: 400 and a rejected row, no new purchase.
    let token = galaxy_jwt(&key, "ITEM_PURCHASED", json!({"purchaseId": "gp-2"}));
    let parts: Vec<&str> = token.split('.').collect();
    let tampered_payload = URL_SAFE_NO_PAD.encode(
        serde_json::to_vec(&json!({
            "iss": "iap.samsungapps.com", "sub": "ITEM_PURCHASED",
            "aud": ["com.example.galaxy"], "iat": now().timestamp(),
            "data": {"purchaseId": "gp-3"},
        }))
        .unwrap(),
    );
    let tampered = format!("{}.{tampered_payload}.{}", parts[0], parts[2]);
    let (status, answer) = call(&router, "/v1/notifications/galaxy/app_galaxy", &tampered).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
    let rejected = client
        .query_one(
            "select rejected, error from store_notifications \
             where store = 'galaxy' and rejected = true",
            &[],
        )
        .await
        .expect("a rejected Galaxy row");
    assert!(rejected.get::<_, bool>("rejected"));
    assert!(
        rejected
            .get::<_, String>("error")
            .contains("signature does not match")
    );

    // An unknown app is 404.
    let (status, answer) = call(&router, "/v1/notifications/galaxy/app_missing", &token).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{answer}");
    assert_eq!(answer["message"], "No Galaxy Store app with this id.");
}

/// `recordCredentialFailure`: Amazon refusing the shared key (RVS 496) is a temporary failure for
/// SNS (500, retried) and marks the app's credentials as failing for the dashboard alert.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn amazon_refused_shared_key_records_the_credential_failure() {
    let database = TestDb::start("").await;
    let url = database.url();
    let key = galaxy_key();
    let client = connect_ready(&url).await;
    seed(&client, &key).await;
    drop(client);

    let amazon = AmazonFake::with_answers(&[(496, json!({}))]);
    let http = Arc::new(HttpFake::default());
    let router = Router::new()
        .merge(crate::notifications::routes())
        .with_state(
            AppState::with_clock(&url, now())
                .with_apple_gateway(http.clone())
                .with_amazon_gateway(amazon.clone()),
        );

    let notification = json!({
        "notificationType": "PURCHASED",
        "appUserId": "user_amzn",
        "receiptId": "rcpt-key",
        "appPackageName": "com.example.amazon",
        "timestamp": now().timestamp_millis(),
    });
    let body = sns_body(&sns_signed(
        "Notification",
        "msg-key-1",
        &notification.to_string(),
    ));
    let (status, answer) = call(&router, "/v1/notifications/amazon/app_amazon", &body).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{answer}");
    assert_eq!(answer["code"], json!(7101));

    let client = connect_ready(&url).await;
    let row = client
        .query_one(
            "select credentials_status, credentials_error, credentials_checked_at from apps \
             where id = 'app_amazon'",
            &[],
        )
        .await
        .unwrap();
    assert_eq!(
        row.get::<_, Option<String>>("credentials_status")
            .as_deref(),
        Some("failing")
    );
    assert!(
        row.get::<_, Option<String>>("credentials_error")
            .unwrap_or_default()
            .contains("RVS 496")
    );
    assert_eq!(
        row.get::<_, Option<DateTime<Utc>>>("credentials_checked_at"),
        Some(now())
    );
}

/// The same for Galaxy: Samsung refusing the service account while re-reading a subscription.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn galaxy_refused_service_account_records_the_credential_failure() {
    let database = TestDb::start("").await;
    let url = database.url();
    let key = galaxy_key();
    let client = connect_ready(&url).await;
    seed(&client, &key).await;
    drop(client);

    let galaxy = GalaxyFake::new(
        json!({
            "purchaseId": "gp-sub",
            "orderId": "order-sub",
            "packageName": "com.example.galaxy",
            "itemId": "galaxy.sub.monthly",
            "itemType": "Subscription",
            "purchaseDate": "2027-01-05 11:00:00",
            "paymentAmount": "4.99",
            "currencyCode": "USD",
            "status": "success",
            "mode": "PRODUCTION",
        }),
        json!({}),
    );
    *galaxy.refuse_token.lock().unwrap() = true;
    let router = Router::new()
        .merge(crate::notifications::routes())
        .with_state(AppState::with_clock(&url, now()).with_galaxy_gateway(galaxy.clone()));

    let token = galaxy_jwt(&key, "ARS_RENEWED", json!({"purchaseId": "gp-sub"}));
    let (status, answer) = call(&router, "/v1/notifications/galaxy/app_galaxy", &token).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{answer}");

    let client = connect_ready(&url).await;
    let row = client
        .query_one(
            "select credentials_status, credentials_error from apps where id = 'app_galaxy'",
            &[],
        )
        .await
        .unwrap();
    assert_eq!(
        row.get::<_, Option<String>>("credentials_status")
            .as_deref(),
        Some("failing")
    );
    assert!(
        row.get::<_, Option<String>>("credentials_error")
            .unwrap_or_default()
            .contains("Samsung refused the service account")
    );
}

// ---- Forwarding (`apps.notification_forward_url`) -------------------------------------------------

async fn set_forward_url(client: &fr_db::Client, app_id: &str, url: &str) {
    client
        .execute(
            "update apps set notification_forward_url = $2 where id = $1",
            &[&app_id, &url],
        )
        .await
        .expect("set the forward URL");
}

async fn forward_status(client: &fr_db::Client, id: &str) -> Option<i32> {
    client
        .query_one(
            "select forward_status from store_notifications where id = $1",
            &[&id],
        )
        .await
        .expect("the notification row")
        .get("forward_status")
}

/// `forwardStoreNotification` for Amazon: `content-type: text/plain; charset=UTF-8` and the SNS
/// message type, once per inserted message.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn amazon_new_messages_are_forwarded_once() {
    let database = TestDb::start("").await;
    let url = database.url();
    let key = galaxy_key();
    let client = connect_ready(&url).await;
    seed(&client, &key).await;
    set_forward_url(&client, "app_amazon", "https://forward.example.com/amazon").await;

    let http = Arc::new(HttpFake::default());
    let forward = Arc::new(ForwardFake::default());
    let router = Router::new()
        .merge(crate::notifications::routes())
        .with_state(
            AppState::with_clock(&url, now())
                .with_apple_gateway(http.clone())
                .with_export_transport(forward.clone()),
        );

    let body = sns_body(&sns_signed("SubscriptionConfirmation", "msg-fwd-1", ""));
    let (status, answer) = call(&router, "/v1/notifications/amazon/app_amazon", &body).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let requests = forward.requests();
    assert_eq!(requests.len(), 1, "{requests:?}");
    assert_eq!(requests[0].method, "POST");
    assert_eq!(requests[0].url, "https://forward.example.com/amazon");
    assert_eq!(requests[0].body, body);
    assert_eq!(
        requests[0].headers,
        vec![
            (
                "content-type".to_owned(),
                "text/plain; charset=UTF-8".to_owned()
            ),
            (
                "x-amz-sns-message-type".to_owned(),
                "SubscriptionConfirmation".to_owned()
            ),
        ]
    );
    assert_eq!(
        forward_status(&client, "amz_app_amazon_msg-fwd-1").await,
        Some(200)
    );

    // SNS's redelivery is a duplicate: not forwarded again.
    let (_, answer) = call(&router, "/v1/notifications/amazon/app_amazon", &body).await;
    assert_eq!(answer, json!({"status": "duplicate"}));
    assert_eq!(forward.requests().len(), 1);

    // A row left unprocessed by an earlier attempt is processed again without a second forward.
    client
        .execute(
            "insert into store_notifications (id, project_id, app_id, store, body, error, \
             forward_status, created_at) values ($1, $2, 'app_amazon', 'amazon', '{}', 'boom', 503, $3)",
            &[&"amz_app_amazon_msg-fwd-2", &PROJECT, &now()],
        )
        .await
        .unwrap();
    let retry = sns_body(&sns_signed("SubscriptionConfirmation", "msg-fwd-2", ""));
    let (status, answer) = call(&router, "/v1/notifications/amazon/app_amazon", &retry).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(forward.requests().len(), 1, "a retry is not forwarded");
    assert_eq!(
        forward_status(&client, "amz_app_amazon_msg-fwd-2").await,
        Some(503)
    );

    // A message without a valid signature is a rejected request: never forwarded.
    let mut tampered = sns_signed("SubscriptionConfirmation", "msg-fwd-3", "");
    tampered.token = Some("token-2".to_owned());
    let (status, answer) = call(
        &router,
        "/v1/notifications/amazon/app_amazon",
        &sns_body(&tampered),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
    assert_eq!(forward.requests().len(), 1);
}

/// On Cloud the outbound guard refuses a private forward URL: recorded as 0, no request.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn amazon_refused_forward_url_records_no_answer() {
    let database = TestDb::start("").await;
    let url = database.url();
    let key = galaxy_key();
    let client = connect_ready(&url).await;
    seed(&client, &key).await;
    set_forward_url(&client, "app_amazon", "http://localhost:8080/amazon").await;

    let http = Arc::new(HttpFake::default());
    let forward = Arc::new(ForwardFake::default());
    let router = Router::new()
        .merge(crate::notifications::routes())
        .with_state(
            AppState::with_clock(&url, now())
                .with_edition(crate::Edition::Cloud)
                .with_apple_gateway(http.clone())
                .with_export_transport(forward.clone()),
        );
    let body = sns_body(&sns_signed("SubscriptionConfirmation", "msg-fwd-cloud", ""));
    let (status, answer) = call(&router, "/v1/notifications/amazon/app_amazon", &body).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert!(forward.requests().is_empty());
    assert_eq!(
        forward_status(&client, "amz_app_amazon_msg-fwd-cloud").await,
        Some(0)
    );
}

/// `forwardStoreNotification` for Samsung: the request's content type, once per inserted
/// notification.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn galaxy_new_notifications_are_forwarded_once() {
    let database = TestDb::start("").await;
    let url = database.url();
    let key = galaxy_key();
    let client = connect_ready(&url).await;
    seed(&client, &key).await;
    set_forward_url(&client, "app_galaxy", "https://forward.example.com/galaxy").await;

    let galaxy = GalaxyFake::new(
        json!({
            "purchaseId": "gp-1",
            "orderId": "order-1",
            "packageName": "com.example.galaxy",
            "itemId": "galaxy.coins",
            "itemType": "Item",
            "purchaseDate": "2027-01-05 11:00:00",
            "paymentAmount": "4.99",
            "currencyCode": "USD",
            "status": "success",
            "mode": "PRODUCTION",
        }),
        json!({}),
    );
    let forward = Arc::new(ForwardFake::default());
    let router = Router::new()
        .merge(crate::notifications::routes())
        .with_state(
            AppState::with_clock(&url, now())
                .with_galaxy_gateway(galaxy.clone())
                .with_export_transport(forward.clone()),
        );

    let token = galaxy_jwt(&key, "ITEM_PURCHASED", json!({"purchaseId": "gp-1"}));
    let (status, answer) = call(&router, "/v1/notifications/galaxy/app_galaxy", &token).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let requests = forward.requests();
    assert_eq!(requests.len(), 1, "{requests:?}");
    assert_eq!(requests[0].body, token);
    // `call` sends `content-type: text/plain`.
    assert_eq!(
        requests[0].headers,
        vec![("content-type".to_owned(), "text/plain".to_owned())]
    );
    let status_of = client
        .query_one(
            "select forward_status from store_notifications \
             where store = 'galaxy' and rejected = false",
            &[],
        )
        .await
        .unwrap()
        .get::<_, Option<i32>>("forward_status");
    assert_eq!(status_of, Some(200));

    let (_, answer) = call(&router, "/v1/notifications/galaxy/app_galaxy", &token).await;
    assert_eq!(answer, json!({"status": "duplicate"}));
    assert_eq!(forward.requests().len(), 1, "a duplicate is not forwarded");
}

/// An Amazon subscription chain owned by `customer`, recorded before the tier change.
async fn seed_amazon_chain(
    client: &fr_db::Client,
    customer: &str,
    app_user_id: &str,
    receipt_id: &str,
    product: &str,
) {
    client
        .execute(
            "insert into customers (id, project_id, original_app_user_id, first_seen, last_seen) \
             values ($1, $2, $3, $4, $4)",
            &[
                &customer,
                &PROJECT,
                &app_user_id,
                &(now() - chrono::Duration::days(10)),
            ],
        )
        .await
        .expect("insert customer");
    client
        .execute(
            "insert into customer_aliases (project_id, app_user_id, customer_id, created_at) \
             values ($1, $2, $3, $4)",
            &[
                &PROJECT,
                &app_user_id,
                &customer,
                &(now() - chrono::Duration::days(10)),
            ],
        )
        .await
        .expect("insert alias");
    client
        .execute(
            "insert into subscriptions (id, project_id, customer_id, app_id, store, store_key, \
             product_identifier, is_sandbox, purchase_date, original_purchase_date, expires_date, \
             period_type, ownership_type, store_transaction_id, original_transaction_id, \
             price_amount, price_currency, price_usd, country_code, updated_at) \
             values ($1, $2, $3, 'app_amazon', 'amazon', $4, $5, false, $6, $6, $7, 'normal', \
             'PURCHASED', $4, $4, 4.99, 'USD', 4.99, 'US', $6)",
            &[
                &format!("sub_{receipt_id}"),
                &PROJECT,
                &customer,
                &receipt_id,
                &product,
                &(now() - chrono::Duration::days(10)),
                &(now() + chrono::Duration::days(20)),
            ],
        )
        .await
        .expect("insert subscription");
}

fn annual_receipt(receipt_id: &str) -> Value {
    let start = now().timestamp_millis();
    json!({
        "receiptId": receipt_id,
        "productId": "amzn.sub.annual",
        "productType": "SUBSCRIPTION",
        "purchaseDate": start,
        "renewalDate": start + 365 * 86_400_000i64,
        "term": "1 Year",
        "autoRenewing": true,
        "countryCode": "US",
    })
}

/// `amazon.test.ts` "an immediate tier change starts a new receipt for the same customer and ends
/// the old chain with PRODUCT_CHANGE" and "an immediate tier change never ends another customer's
/// chain".
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn amazon_immediate_tier_change_ends_the_old_chain_with_product_change() {
    let database = TestDb::start("").await;
    let url = database.url();
    let key = galaxy_key();
    let client = connect_ready(&url).await;
    seed(&client, &key).await;
    client
        .execute(
            "insert into products (id, project_id, app_id, store_identifier, type, duration) \
             values ('prod_amzn_annual', $1, 'app_amazon', 'amzn.sub.annual', 'subscription', 'P1Y')",
            &[&PROJECT],
        )
        .await
        .expect("insert the annual product");
    seed_amazon_chain(
        &client,
        "cus_fire",
        "fire_user",
        "rcpt-monthly",
        "amzn.sub.monthly",
    )
    .await;
    seed_amazon_chain(
        &client,
        "cus_victim",
        "victim",
        "rcpt-victim",
        "amzn.sub.monthly",
    )
    .await;
    seed_amazon_chain(
        &client,
        "cus_someone",
        "someone",
        "rcpt-other",
        "amzn.sub.annual",
    )
    .await;

    let amazon = AmazonFake::with_answers(&[
        (200, annual_receipt("rcpt-annual")),
        (200, annual_receipt("rcpt-other")),
    ]);
    let http = Arc::new(HttpFake::default());
    let router = Router::new()
        .merge(crate::notifications::routes())
        .with_state(
            AppState::with_clock(&url, now())
                .with_apple_gateway(http.clone())
                .with_amazon_gateway(amazon.clone()),
        );

    // 1. The new receipt names the one it cancelled: the new chain belongs to the same customer
    // and the old one ends now with PRODUCT_CHANGE.
    let notification = json!({
        "notificationType": "SUBSCRIPTION_MODIFIED_IMMEDIATE",
        "appUserId": "amzn-user",
        "receiptId": "rcpt-annual",
        "relatedReceipts": { "cancelledReceiptId": "rcpt-monthly" },
        "appPackageName": "com.example.amazon",
        "timestamp": now().timestamp_millis(),
    });
    let body = sns_body(&sns_signed(
        "Notification",
        "msg-tier-1",
        &notification.to_string(),
    ));
    let (status, answer) = call(&router, "/v1/notifications/amazon/app_amazon", &body).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer, json!({"status": "processed"}));

    let new_chain = client
        .query_one(
            "select customer_id, product_identifier from subscriptions where store_key = 'rcpt-annual'",
            &[],
        )
        .await
        .expect("the new chain");
    assert_eq!(new_chain.get::<_, String>("customer_id"), "cus_fire");
    assert_eq!(
        new_chain.get::<_, String>("product_identifier"),
        "amzn.sub.annual"
    );
    let events: Vec<Value> = client
        .query(
            "select payload -> 'event' as event from events where customer_id = 'cus_fire' \
             order by event_timestamp_ms, id",
            &[],
        )
        .await
        .expect("events")
        .iter()
        .map(|row| row.get::<_, Value>("event"))
        .collect();
    let summary: Vec<(String, String, String)> = events
        .iter()
        .map(|event| {
            (
                event["type"].as_str().unwrap_or_default().to_owned(),
                event["product_id"].as_str().unwrap_or_default().to_owned(),
                event["app_user_id"].as_str().unwrap_or_default().to_owned(),
            )
        })
        .collect();
    let mut summary_sorted = summary.clone();
    summary_sorted.sort();
    assert_eq!(
        summary_sorted,
        vec![
            (
                "INITIAL_PURCHASE".to_owned(),
                "amzn.sub.annual".to_owned(),
                "fire_user".to_owned()
            ),
            (
                "PRODUCT_CHANGE".to_owned(),
                "amzn.sub.monthly".to_owned(),
                "fire_user".to_owned()
            ),
        ],
        "{events:?}"
    );
    let change = events
        .iter()
        .find(|event| event["type"] == json!("PRODUCT_CHANGE"))
        .expect("the PRODUCT_CHANGE event");
    assert_eq!(change["original_transaction_id"], json!("rcpt-monthly"));
    assert_eq!(change["store"], json!("AMAZON"));
    assert_eq!(change["expiration_at_ms"], json!(now().timestamp_millis()));
    assert!(change.get("new_product_id").is_none(), "{change}");
    let old = client
        .query_one(
            "select expires_date, auto_renew_product_id, expired_event_at from subscriptions \
             where store_key = 'rcpt-monthly'",
            &[],
        )
        .await
        .expect("the old chain");
    assert_eq!(
        old.get::<_, Option<DateTime<Utc>>>("expires_date"),
        Some(now())
    );
    assert_eq!(
        old.get::<_, Option<String>>("auto_renew_product_id")
            .as_deref(),
        Some("amzn.sub.annual")
    );
    assert_eq!(
        old.get::<_, Option<DateTime<Utc>>>("expired_event_at"),
        Some(now())
    );

    // 2. A receipt of another customer that names this one's receipt ends nothing.
    let notification = json!({
        "notificationType": "SUBSCRIPTION_MODIFIED_IMMEDIATE",
        "appUserId": "amzn-user-2",
        "receiptId": "rcpt-other",
        "relatedReceipts": { "cancelledReceiptId": "rcpt-victim" },
        "appPackageName": "com.example.amazon",
        "timestamp": now().timestamp_millis(),
    });
    let body = sns_body(&sns_signed(
        "Notification",
        "msg-tier-2",
        &notification.to_string(),
    ));
    let (status, answer) = call(&router, "/v1/notifications/amazon/app_amazon", &body).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let victim = client
        .query_one(
            "select expires_date from subscriptions where store_key = 'rcpt-victim'",
            &[],
        )
        .await
        .expect("the victim's chain");
    assert_eq!(
        victim.get::<_, Option<DateTime<Utc>>>("expires_date"),
        Some(now() + chrono::Duration::days(20))
    );
    assert_eq!(
        count(
            &client,
            "select count(*) as n from events where type = 'PRODUCT_CHANGE'"
        )
        .await,
        1
    );
}
