//! `POST /v1/receipts` with a Roku app's key against a real database, with Roku Pay's
//! `validate-transaction` answers recorded behind the outbound transport seam.
//!
//! Mirrors `apps/server/test/roku.test.ts`:
//! - a subscription transaction is validated with the app's trimmed, URL-encoded key, keyed by its
//!   original transaction id and priced from Roku; posting it again records nothing;
//! - a posted `trial_duration` makes the first period a trial; a one-time product is a
//!   non-renewing purchase; an upgrade ends the plans it cancelled;
//! - an unknown transaction (404, a non-success status) and a malformed id (400) are 400 `7103`;
//!   `UNAUTHORIZED` is 500 `7101` and marks the credentials failing; Roku down or unreachable is
//!   503 `7101` and never quotes the URL; no key is 500 `7101`.
//!
//! And `POST /v1/notifications/roku/{app_id}` (`stores/roku/notifications.ts`): a push signed with
//! a key of Roku's key set re-validates its transaction and applies it, answering the push's
//! `responseKey`; a redelivery applies nothing; a `Refund` refunds the period; a body Roku did not
//! sign is 400; a transaction Roku does not know is acknowledged and recorded on the row.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::Body;
use base64::Engine as _;
use chrono::{DateTime, Utc};
use fr_api::AppState;
use fr_api::webhook_delivery::{
    ExportFuture, ExportTransport, HttpError, HttpRequest, HttpResponse,
};
use fr_db::{Client, Executor};
use fr_test_support::{TestDb as Database, connect_ready};
use http::{Method, Request, StatusCode, header};
use serde_json::{Value, json};
use tower::ServiceExt;

const PROJECT: &str = "proj_roku_rcpt";
const KEY: &str = "roku_rcpt_key";
/// 2026-09-01T12:00:00Z.
const T0: i64 = 1_788_264_000_000;
const ROKU: &str = "https://apipub.roku.com/listen/transaction-service.svc/validate-transaction/";

const SEED: &str = include_str!("sqlite/roku_receipts_seed.sql");

fn now() -> DateTime<Utc> {
    DateTime::from_timestamp_millis(T0).expect("a valid timestamp")
}

// ---- Recorded Roku Pay answers ------------------------------------------------------------------

#[derive(Default)]
struct FakeRoku {
    /// Transaction id → (HTTP status, body).
    answers: Mutex<HashMap<String, (u16, String)>>,
    urls: Mutex<Vec<String>>,
    /// The connection fails (the error text quotes the URL, as a real client's would).
    unreachable: Mutex<bool>,
    /// Roku's key sets (`partner-jwks.json`, `partner-jwks-test.json`).
    jwks: Mutex<Value>,
}

impl FakeRoku {
    fn answer(&self, id: &str, status: u16, body: Value) {
        self.answers
            .lock()
            .unwrap()
            .insert(id.to_owned(), (status, body.to_string()));
    }

    fn urls(&self) -> Vec<String> {
        self.urls.lock().unwrap().clone()
    }
}

impl ExportTransport for FakeRoku {
    fn send<'a>(&'a self, request: HttpRequest) -> ExportFuture<'a> {
        Box::pin(async move {
            assert_eq!(request.method, "GET");
            assert!(
                request
                    .headers
                    .iter()
                    .any(|(name, value)| name == "accept" && value == "application/json")
            );
            self.urls.lock().unwrap().push(request.url.clone());
            if *self.unreachable.lock().unwrap() {
                return Err(HttpError {
                    message: format!("error sending request for url ({})", request.url),
                    ms: 1,
                });
            }
            if request.url.starts_with("https://assets.cs.roku.com/keys/") {
                return Ok(HttpResponse {
                    status: 200,
                    body: self.jwks.lock().unwrap().to_string(),
                    ms: 1,
                });
            }
            let id = request
                .url
                .rsplit('/')
                .next()
                .unwrap_or_default()
                .to_owned();
            let (status, body) = self
                .answers
                .lock()
                .unwrap()
                .get(&id)
                .cloned()
                .unwrap_or((404, String::new()));
            Ok(HttpResponse {
                status,
                body,
                ms: 1,
            })
        })
    }
}

/// A validated transaction as Roku Pay returns it (WCF dates, a lower-case currency).
fn transaction(id: &str, original: &str, product: &str, expires: Option<&str>) -> Value {
    json!({
        "transactionId": id, "OriginalTransactionId": original,
        "purchaseDate": "/Date(1788264000000+0000)/",
        "originalPurchaseDate": "/Date(1788264000000+0000)/",
        "expirationDate": expires, "productId": product, "productName": "Premium",
        "channelName": "Example", "amount": 4.99, "total": 4.99, "currency": "usd",
        "quantity": 1, "rokuCustomerId": "roku-customer", "isEntitled": true,
        "cancelled": false, "status": "Success", "errorCode": null, "errorDetails": null,
        "errorMessage": "",
    })
}

// ---- The harness -------------------------------------------------------------------------------

struct Harness {
    db: Database,
    fake: Arc<FakeRoku>,
}

impl Harness {
    async fn start() -> Self {
        Self {
            db: Database::start(SEED).await,
            fake: Arc::new(FakeRoku::default()),
        }
    }

    fn router(&self) -> Router {
        fr_api::router_with_state(
            AppState::with_clock(self.db.url(), now()).with_export_transport(self.fake.clone()),
        )
    }

    async fn client(&self) -> Client {
        connect_ready(&self.db.url()).await
    }

    /// The Roku SDK's post: `X-Platform: roku`, the transaction id as `fetch_token`.
    async fn post(&self, id: &str, product: &str, extra: Value) -> (StatusCode, Value) {
        let mut body = json!({
            "fetch_token": id, "product_ids": [product], "app_user_id": "roku_user",
            "is_restore": false, "observer_mode": false, "price": "$4.99",
        });
        if let (Value::Object(body), Value::Object(extra)) = (&mut body, extra) {
            body.extend(extra);
        }
        let response = self
            .router()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v1/receipts")
                    .header("authorization", format!("Bearer {KEY}"))
                    .header("x-platform", "roku")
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

    async fn events(&self) -> Vec<Value> {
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
            .collect()
    }

    async fn credentials_status(&self) -> Option<String> {
        self.client()
            .await
            .query_one(
                "select credentials_status from apps where id = 'app_roku'",
                &[],
            )
            .await
            .expect("the app")
            .get(0)
    }
}

fn types(events: &[Value]) -> Vec<&str> {
    events
        .iter()
        .filter_map(|event| event["type"].as_str())
        .collect()
}

// ---- Tests -------------------------------------------------------------------------------------

#[tokio::test(flavor = "current_thread")]
async fn a_subscription_is_validated_with_roku_pay_and_keyed_by_its_first_transaction() {
    let h = Harness::start().await;
    h.fake.answer(
        "tx-2",
        200,
        transaction(
            "tx-2",
            "tx-1",
            "premium_monthly",
            Some("2026-10-01T12:00:00"),
        ),
    );
    let (status, body) = h.post("tx-2", "premium_monthly", json!({})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    // The trimmed key, URL-encoded, then the transaction id.
    assert_eq!(h.fake.urls(), vec![format!("{ROKU}rk%2Fkey%201/tx-2")]);
    let subscriber = &body["subscriber"];
    assert_eq!(
        subscriber["entitlements"]["pro"]["expires_date"],
        "2026-10-01T12:00:00Z"
    );
    let subscription = &subscriber["subscriptions"]["premium_monthly"];
    assert_eq!(subscription["store"], "roku");
    assert_eq!(subscription["store_transaction_id"], "tx-2");
    assert_eq!(subscription["is_sandbox"], false);
    assert_eq!(
        body["purchased_products"]["premium_monthly"],
        json!({"should_consume": false})
    );
    let events = h.events().await;
    assert_eq!(types(&events), vec!["INITIAL_PURCHASE"]);
    assert_eq!(events[0]["store"], "ROKU");
    assert_eq!(events[0]["original_transaction_id"], "tx-1");
    assert_eq!(events[0]["price_in_purchased_currency"], json!(4.99));
    assert_eq!(events[0]["currency"], "USD");
    assert_eq!(events[0]["period_type"], "NORMAL");
    let key: String = h
        .client()
        .await
        .query_one(
            "select store_key from subscriptions where project_id = $1",
            &[&PROJECT],
        )
        .await
        .expect("the chain")
        .get(0);
    assert_eq!(key, "tx-1");

    // Posting it again changes nothing.
    let (status, _) = h.post("tx-2", "premium_monthly", json!({})).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(types(&h.events().await), vec!["INITIAL_PURCHASE"]);
}

#[tokio::test(flavor = "current_thread")]
async fn a_posted_trial_duration_makes_the_first_period_a_trial() {
    let h = Harness::start().await;
    h.fake.answer(
        "tx-t",
        200,
        transaction(
            "tx-t",
            "tx-t",
            "premium_monthly",
            Some("2026-09-08T12:00:00Z"),
        ),
    );
    let (status, body) = h
        .post("tx-t", "premium_monthly", json!({"trial_duration": "P1W"}))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["subscriber"]["subscriptions"]["premium_monthly"]["period_type"],
        "trial"
    );
    let events = h.events().await;
    assert_eq!(events[0]["period_type"], "TRIAL");
    assert_eq!(events[0]["price_in_purchased_currency"], json!(0));
}

#[tokio::test(flavor = "current_thread")]
async fn a_one_time_product_is_a_non_renewing_purchase() {
    let h = Harness::start().await;
    h.fake
        .answer("tx-life", 200, transaction("tx-life", "", "lifetime", None));
    let (status, body) = h.post("tx-life", "lifetime", json!({})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["subscriber"]["entitlements"]["pro"]["expires_date"],
        Value::Null
    );
    assert_eq!(
        body["subscriber"]["non_subscriptions"]["lifetime"][0]["store"],
        "roku"
    );
    assert_eq!(types(&h.events().await), vec!["NON_RENEWING_PURCHASE"]);
}

#[tokio::test(flavor = "current_thread")]
async fn an_upgrade_ends_the_plan_it_cancelled() {
    let h = Harness::start().await;
    h.fake.answer(
        "tx-m",
        200,
        transaction(
            "tx-m",
            "tx-m",
            "premium_monthly",
            Some("2026-09-20T12:00:00Z"),
        ),
    );
    let (status, _) = h.post("tx-m", "premium_monthly", json!({})).await;
    assert_eq!(status, StatusCode::OK);

    let mut annual = transaction(
        "tx-a",
        "tx-a",
        "premium_annual",
        Some("2027-09-01T12:00:00Z"),
    );
    annual["cancelledTransactionIds"] = json!(["tx-m"]);
    h.fake.answer("tx-a", 200, annual);
    let mut monthly = transaction(
        "tx-m",
        "tx-m",
        "premium_monthly",
        Some("2026-09-20T12:00:00Z"),
    );
    monthly["cancelled"] = json!(true);
    monthly["isEntitled"] = json!(false);
    h.fake.answer("tx-m", 200, monthly);
    let (status, body) = h.post("tx-a", "premium_annual", json!({})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let subscriptions = &body["subscriber"]["subscriptions"];
    assert_eq!(
        subscriptions["premium_monthly"]["expires_date"],
        "2026-09-01T12:00:00Z"
    );
    assert_eq!(
        subscriptions["premium_annual"]["expires_date"],
        "2027-09-01T12:00:00Z"
    );
    assert_eq!(
        body["subscriber"]["entitlements"]["pro"]["product_identifier"],
        "premium_annual"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn roku_refusals_answer_like_the_typescript() {
    let h = Harness::start().await;
    // Unknown (404) and a non-success status: 400 7103.
    let (status, body) = h.post("tx-unknown", "premium_monthly", json!({})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["code"], json!(7103));
    assert_eq!(
        body["message"],
        "Roku: Roku does not know this transaction."
    );
    h.fake.answer(
        "tx-fail",
        200,
        json!({"status": "Failure", "errorMessage": "Invalid transaction"}),
    );
    let (status, body) = h.post("tx-fail", "premium_monthly", json!({})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        body["message"],
        "Roku: Roku does not know this transaction (Invalid transaction)."
    );
    // A malformed id: Roku's 400.
    h.fake
        .answer("bad", 400, json!({"Message": "Invalid URI format."}));
    let (status, body) = h.post("bad", "premium_monthly", json!({})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["code"], json!(7103));
    assert_eq!(h.credentials_status().await, None);

    // Roku down: 503, retried by the SDK; nothing marks the credentials.
    h.fake.answer("tx-down", 503, json!({}));
    let (status, body) = h.post("tx-down", "premium_monthly", json!({})).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert_eq!(body["code"], json!(7101));
    assert_eq!(
        body["message"],
        "Roku Pay is temporarily unavailable: Roku Pay answered 503. Try again later."
    );
    // Unreachable: the answer never quotes the URL (it holds the API key).
    *h.fake.unreachable.lock().unwrap() = true;
    let (status, body) = h.post("tx-down", "premium_monthly", json!({})).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert!(!body.to_string().contains("rk%2Fkey"), "{body}");
    *h.fake.unreachable.lock().unwrap() = false;
    assert_eq!(h.credentials_status().await, None);

    // A refused key: 500 7101 and the app's credentials are marked failing.
    h.fake.answer(
        "tx-auth",
        200,
        json!({"status": "Failure", "errorMessage": "UNAUTHORIZED"}),
    );
    let (status, body) = h.post("tx-auth", "premium_monthly", json!({})).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{body}");
    assert_eq!(body["code"], json!(7101));
    assert!(
        body["message"]
            .as_str()
            .unwrap()
            .starts_with("Roku credentials problem: Roku rejected the API key"),
        "{body}"
    );
    assert_eq!(h.credentials_status().await.as_deref(), Some("failing"));
    assert!(h.events().await.is_empty());
}

#[tokio::test(flavor = "current_thread")]
async fn an_app_without_a_roku_key_is_a_500() {
    let h = Harness::start().await;
    h.client()
        .await
        .execute(
            "update apps set credentials = '{}' where id = 'app_roku'",
            &[],
        )
        .await
        .expect("credentials");
    let (status, body) = h.post("tx-1", "premium_monthly", json!({})).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{body}");
    assert_eq!(body["code"], json!(7101));
    assert!(h.fake.urls().is_empty());
}

// ---- Push notifications ------------------------------------------------------------------------

const KID: &str = "ROKU-PARTNER-SERVICE-TEST-1";

fn b64url(bytes: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

/// A throwaway key published as Roku's test key set.
fn publish_key(h: &Harness) -> rsa::RsaPrivateKey {
    use rsa::traits::PublicKeyParts;
    let private = rsa::RsaPrivateKey::new(&mut rand::thread_rng(), 2048).expect("an RSA key");
    let public = rsa::RsaPublicKey::from(&private);
    *h.fake.jwks.lock().unwrap() = json!({ "keys": [{
        "kty": "RSA", "kid": KID, "use": "sig",
        "n": b64url(&public.n().to_bytes_be()), "e": b64url(&public.e().to_bytes_be()),
    }] });
    private
}

fn signed_push(private: &rsa::RsaPrivateKey, message: Value, key: &str) -> String {
    use rsa::signature::{SignatureEncoding, Signer};
    let header = json!({ "alg": "RS256", "kid": KID, "typ": "JWT" });
    let claims = json!({
        "iss": "Roku, Inc. urn:roku:apps:partner-service.roku.com",
        "iat": T0 / 1000, "exp": T0 / 1000 + 600,
        "x-Roku-message-type": "roku.rpay.push", "x-Roku-message-key": key,
        "x-Roku-message": base64::engine::general_purpose::STANDARD.encode(message.to_string()),
    });
    let input = format!(
        "{}.{}",
        b64url(header.to_string().as_bytes()),
        b64url(claims.to_string().as_bytes())
    );
    let signature =
        rsa::pkcs1v15::SigningKey::<sha2::Sha256>::new(private.clone()).sign(input.as_bytes());
    format!("{input}.{}", b64url(&signature.to_bytes()))
}

impl Harness {
    async fn push(&self, app: &str, body: String) -> (StatusCode, String) {
        let response = self
            .router()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri(format!("/v1/notifications/roku/{app}"))
                    .header(header::CONTENT_TYPE, "text/plain")
                    .body(Body::from(body))
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
            .await
            .unwrap();
        (status, String::from_utf8_lossy(&bytes).into_owned())
    }

    /// A processed row's error and environment.
    async fn notification(&self, id: &str) -> (Option<String>, Option<String>) {
        let row = self
            .client()
            .await
            .query_one(
                "select processed_at is not null as done, error, environment \
                 from store_notifications where id = $1",
                &[&id],
            )
            .await
            .expect("the notification row");
        let done: bool = row.get("done");
        assert!(done, "the row was not processed");
        (row.get("error"), row.get("environment"))
    }
}

#[tokio::test(flavor = "current_thread")]
async fn a_signed_push_revalidates_its_transaction_and_answers_the_response_key() {
    let h = Harness::start().await;
    h.client()
        .await
        .execute(
            "update apps set credentials = '{\"roku_api_key\": \"key\", \"roku_channel_id\": \"1234\"}' \
             where id = 'app_roku'",
            &[],
        )
        .await
        .expect("credentials");
    h.fake.answer(
        "tx-1",
        200,
        transaction(
            "tx-1",
            "tx-1",
            "premium_monthly",
            Some("2026-09-02T12:00:00Z"),
        ),
    );
    let (status, _) = h.post("tx-1", "premium_monthly", json!({})).await;
    assert_eq!(status, StatusCode::OK);
    let private = publish_key(&h);

    // The renewal: Roku's push names the new transaction, which is validated again.
    let mut renewal = transaction(
        "tx-2",
        "tx-1",
        "premium_monthly",
        Some("2026-10-02T12:00:00Z"),
    );
    renewal["purchaseDate"] = json!("2026-09-02T12:00:00Z");
    h.fake.answer("tx-2", 200, renewal);
    let message = json!({
        "transactionType": "Sale", "transactionId": "tx-2", "channelId": 1234,
        "eventDate": "2026-09-01T12:00:00Z", "responseKey": "rk-2",
    });
    let token = signed_push(&private, message, "mk-2");
    let (status, body) = h.push("app_roku", token.clone()).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, "rk-2");
    assert_eq!(
        types(&h.events().await),
        vec!["INITIAL_PURCHASE", "RENEWAL"]
    );
    let (error, environment) = h.notification("roku_app_roku_mk-2").await;
    assert_eq!(error, None);
    assert_eq!(environment.as_deref(), Some("sandbox"));
    // A redelivery applies nothing again.
    let (status, body) = h.push("app_roku", token).await;
    assert_eq!((status, body.as_str()), (StatusCode::OK, "rk-2"));
    assert_eq!(types(&h.events().await).len(), 2);

    // A refund of that period.
    let refund = json!({
        "transactionType": "Refund", "transactionId": "tx-2", "channelId": "1234",
        "eventDate": "2026-09-01T11:00:00Z", "responseKey": "rk-3",
    });
    let (status, body) = h
        .push("app_roku", signed_push(&private, refund, "mk-3"))
        .await;
    assert_eq!((status, body.as_str()), (StatusCode::OK, "rk-3"));
    let refunded: bool = h
        .client()
        .await
        .query_one(
            "select refunded_at is not null as refunded from subscriptions where store_key = 'tx-1'",
            &[],
        )
        .await
        .expect("the chain")
        .get(0);
    assert!(refunded);

    // A transaction Roku does not know, for this app's channel: acknowledged, recorded on the row.
    let unknown = json!({
        "transactionType": "Sale", "transactionId": "tx-404", "channelId": 1234, "responseKey": "rk-4",
    });
    let (status, body) = h
        .push("app_roku", signed_push(&private, unknown, "mk-4"))
        .await;
    assert_eq!((status, body.as_str()), (StatusCode::OK, "rk-4"));
    let (error, _) = h.notification("roku_app_roku_mk-4").await;
    assert_eq!(
        error.as_deref(),
        Some("Roku: Roku does not know this transaction.")
    );
}

#[tokio::test(flavor = "current_thread")]
async fn a_push_roku_did_not_sign_is_refused() {
    let h = Harness::start().await;
    let private = publish_key(&h);
    let (status, body) = h.push("app_roku", "not a jwt".to_owned()).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let body: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(
        body["message"],
        "The body is not a signed Roku notification (a JWT)."
    );
    // Signed with another key under Roku's key id.
    let token = signed_push(
        &private,
        json!({"transactionType": "Sale", "transactionId": "tx-1"}),
        "mk-x",
    );
    publish_key(&h);
    let (status, body) = h.push("app_roku", token).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(
        body.contains("signature or dates do not check out"),
        "{body}"
    );
    assert!(h.events().await.is_empty());
    // No Roku app with this id.
    let (status, _) = h.push("app_none", "x.y.z".to_owned()).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}
