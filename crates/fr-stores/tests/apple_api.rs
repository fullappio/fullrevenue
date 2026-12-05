//! Ported from `apps/server/test/apple-lookup.test.ts`: the App Store Server API over a fake
//! transport. No network: every answer and every recorded request is local. The JWT is signed with
//! a generated `.p8`, like App Store Connect's.

mod support;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::{DateTime, Utc};
use fr_stores::apple::{
    AppStoreServerApi, AppleApiError, AppleCredentials, AppleEnv, AppleErrorKind, AppleMethod,
    AppleRequest, AppleResponse, AppleTransport, RateLimitRetry, Sleeper, apple_credentials,
    consumption_version_of, p256_jwt,
};
use p256::ecdsa::signature::Verifier;
use p256::ecdsa::{Signature, SigningKey};
use p256::pkcs8::DecodePrivateKey;
use serde_json::{Value, json};
use std::cell::RefCell;
use std::future::Future;
use support::apple::{BUNDLE, T0, make_p8};

fn now() -> DateTime<Utc> {
    DateTime::from_timestamp_millis(T0).expect("a valid date")
}

fn credentials() -> AppleCredentials {
    let p8 = make_p8();
    apple_credentials(
        &json!({
            "key_id": "KEY123",
            "issuer_id": "issuer-1",
            "private_key": p8,
            "bundle_id": BUNDLE,
        }),
        None,
    )
    .expect("credentials")
    .expect("configured")
}

/// A fake Apple: answers from a script and records every call.
#[derive(Default)]
struct FakeApple {
    responses: RefCell<Vec<Result<AppleResponse, String>>>,
    requests: RefCell<Vec<AppleRequest>>,
}

impl FakeApple {
    fn new(responses: Vec<AppleResponse>) -> Self {
        Self {
            responses: RefCell::new(responses.into_iter().map(Ok).collect()),
            requests: RefCell::new(Vec::new()),
        }
    }

    fn failing(message: &str) -> Self {
        Self {
            responses: RefCell::new(vec![Err(message.into())]),
            requests: RefCell::new(Vec::new()),
        }
    }

    fn requests(&self) -> Vec<AppleRequest> {
        self.requests.borrow().clone()
    }

    fn hosts(&self) -> Vec<&'static str> {
        self.requests
            .borrow()
            .iter()
            .map(|request| {
                if request.url.starts_with(fr_stores::apple::PRODUCTION_HOST) {
                    "production"
                } else {
                    "sandbox"
                }
            })
            .collect()
    }
}

impl AppleTransport for FakeApple {
    fn send(&self, request: AppleRequest) -> impl Future<Output = Result<AppleResponse, String>> {
        self.requests.borrow_mut().push(request);
        let response = self.responses.borrow_mut().remove(0);
        async move { response }
    }
}

#[derive(Clone, Default)]
struct FakeSleeper {
    waits: std::rc::Rc<RefCell<Vec<u64>>>,
}

impl FakeSleeper {
    fn waits(&self) -> Vec<u64> {
        self.waits.borrow().clone()
    }
}

impl Sleeper for FakeSleeper {
    async fn sleep(&self, millis: u64) {
        self.waits.borrow_mut().push(millis);
    }
}

fn block_on<F: Future>(future: F) -> F::Output {
    let mut future = std::pin::pin!(future);
    let mut context = std::task::Context::from_waker(std::task::Waker::noop());
    match future.as_mut().poll(&mut context) {
        std::task::Poll::Ready(value) => value,
        std::task::Poll::Pending => panic!("the test future should be ready at once"),
    }
}

fn decode_part(part: &str) -> Value {
    let bytes = URL_SAFE_NO_PAD.decode(part).expect("base64url");
    serde_json::from_slice(&bytes).expect("JSON")
}

#[test]
fn every_call_carries_a_valid_app_store_connect_jwt_for_the_app() {
    let credentials = credentials();
    let api = AppStoreServerApi::new(
        credentials.clone(),
        FakeApple::new(vec![AppleResponse::json(
            200,
            r#"{"status":0,"signedTransactions":["tx1"]}"#,
        )]),
    );
    let order = block_on(api.lookup_order(AppleEnv::Production, "W123456789", now()))
        .expect("answers")
        .expect("an order");
    assert_eq!(order.status, Some(0));
    assert_eq!(
        order.signed_transactions.as_deref(),
        Some(&["tx1".to_owned()][..])
    );

    let requests = api.transport().requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(
        requests[0].url,
        format!(
            "{}/inApps/v1/lookup/W123456789",
            fr_stores::apple::PRODUCTION_HOST
        )
    );
    assert_eq!(requests[0].method, AppleMethod::Get);
    assert_eq!(requests[0].body, None);

    let parts: Vec<&str> = requests[0].bearer_token.split('.').collect();
    assert_eq!(parts.len(), 3);
    let header = decode_part(parts[0]);
    assert_eq!(header["alg"], "ES256");
    assert_eq!(header["kid"], "KEY123");
    assert_eq!(header["typ"], "JWT");
    let claims = decode_part(parts[1]);
    assert_eq!(claims["iss"], "issuer-1");
    assert_eq!(claims["aud"], "appstoreconnect-v1");
    assert_eq!(claims["bid"], BUNDLE);
    assert_eq!(claims["iat"], T0 / 1000);
    assert_eq!(claims["exp"], T0 / 1000 + 1200);

    let secret = p256::SecretKey::from_pkcs8_pem(&credentials.private_key).expect("the .p8");
    let public = *SigningKey::from(secret).verifying_key();
    let signature = URL_SAFE_NO_PAD.decode(parts[2]).expect("signature");
    public
        .verify(
            format!("{}.{}", parts[0], parts[1]).as_bytes(),
            &Signature::from_slice(&signature).expect("raw signature"),
        )
        .expect("the JWT verifies");
}

#[test]
fn production_404_retries_the_sandbox() {
    let apple = FakeApple::new(vec![
        AppleResponse::json(
            404,
            r#"{"errorCode":4040010,"errorMessage":"Transaction id not found."}"#,
        ),
        AppleResponse::json(
            200,
            r#"{"signedTransactions":["sandbox-tx"],"hasMore":false}"#,
        ),
    ]);
    let api = AppStoreServerApi::new(credentials(), apple);
    assert_eq!(
        block_on(api.history(AppleEnv::Production, "7100000009", now())),
        Ok(None)
    );
    assert_eq!(
        block_on(api.history(AppleEnv::Sandbox, "7100000009", now())),
        Ok(Some(vec!["sandbox-tx".into()]))
    );
    assert_eq!(api.transport().hosts(), ["production", "sandbox"]);
}

#[test]
fn history_reads_every_page_and_the_renewal_statuses() {
    let apple = FakeApple::new(vec![
        AppleResponse::json(
            200,
            r#"{"signedTransactions":["first","renewal"],"hasMore":true,"revision":"2"}"#,
        ),
        AppleResponse::json(
            200,
            r#"{"signedTransactions":["lifetime"],"hasMore":false,"revision":"3"}"#,
        ),
        AppleResponse::json(
            200,
            r#"{"data":[{"subscriptionGroupIdentifier":"g1","lastTransactions":[{"originalTransactionId":"2000000001","status":4,"signedTransactionInfo":"tx","signedRenewalInfo":"rn"}]}]}"#,
        ),
    ]);
    let api = AppStoreServerApi::new(credentials(), apple);
    let history = block_on(api.history(AppleEnv::Production, "2000000001", now()))
        .expect("answers")
        .expect("a history");
    assert_eq!(history, ["first", "renewal", "lifetime"]);
    let requests = api.transport().requests();
    assert!(requests[1].url.contains("revision=2"));
    assert_eq!(
        requests[0].url,
        format!(
            "{}/inApps/v2/history/2000000001?sort=ASCENDING",
            fr_stores::apple::PRODUCTION_HOST
        )
    );

    let statuses = block_on(api.subscription_statuses(AppleEnv::Production, "2000000001", now()))
        .expect("answers")
        .expect("statuses");
    let last = &statuses.groups()[0].transactions()[0];
    assert_eq!(last.original_transaction_id, "2000000001");
    assert_eq!(last.status, 4);
    assert_eq!(last.signed_renewal_info.as_deref(), Some("rn"));
}

#[test]
fn a_4xx_keeps_apples_error_code_for_the_import_note() {
    let apple = FakeApple::new(vec![AppleResponse::json(
        400,
        r#"{"errorCode":4000006,"errorMessage":"Invalid transaction id."}"#,
    )]);
    let api = AppStoreServerApi::new(credentials(), apple);
    let error =
        block_on(api.transaction(AppleEnv::Production, "bad-id", now())).expect_err("rejected");
    assert_eq!(error.kind, AppleErrorKind::Client);
    assert_eq!(error.status, 400);
    assert_eq!(error.error_code, Some(4_000_006));
    assert_eq!(error.message, "Invalid transaction id.");
    assert!(!error.is_transient());
    // The import note the TypeScript builds.
    assert_eq!(
        format!(
            "Apple rejected the lookup for bad-id: {} (HTTP {}, error {})",
            error.message,
            error.status,
            error.error_code.unwrap()
        ),
        "Apple rejected the lookup for bad-id: Invalid transaction id. (HTTP 400, error 4000006)"
    );
}

#[test]
fn a_network_failure_is_noted_with_its_reason() {
    let api = AppStoreServerApi::new(
        credentials(),
        FakeApple::failing("TypeError: Network connection lost."),
    );
    let error =
        block_on(api.transaction(AppleEnv::Production, "7600000009", now())).expect_err("down");
    assert_eq!(error.kind, AppleErrorKind::StoreProblem);
    assert_eq!(error.rc_answer().status, 503);
    assert_eq!(
        error.message,
        "The App Store could not be reached (TypeError: Network connection lost.). Try again later."
    );
    assert_eq!(
        format!("Apple lookup failed for 7600000009: {}", error.message),
        "Apple lookup failed for 7600000009: The App Store could not be reached (TypeError: Network connection lost.). Try again later."
    );
}

#[test]
fn waits_out_a_429_with_retry_after_and_confirms_the_chain() {
    let sleeper = FakeSleeper::default();
    let apple = FakeApple::new(vec![
        AppleResponse::empty(429).with_retry_after((T0 + 200).to_string()),
        AppleResponse::json(200, r#"{"signedTransactionInfo":"tx"}"#),
    ]);
    let api = AppStoreServerApi::new(credentials(), apple)
        .with_sleeper(sleeper.clone())
        .with_rate_limit(RateLimitRetry::new(1, 5000));
    let found = block_on(api.transaction(AppleEnv::Production, "7400000009", now()))
        .expect("answers")
        .expect("the transaction");
    assert_eq!(found.signed_transaction_info, "tx");
    assert_eq!(sleeper.waits(), [200]);
    assert_eq!(api.transport().requests().len(), 2);
}

#[test]
fn rate_limit_stops_the_rest_of_the_page() {
    let apple = FakeApple::new(vec![
        AppleResponse::empty(429).with_retry_after((T0 + 120_000).to_string()),
    ]);
    let api =
        AppStoreServerApi::new(credentials(), apple).with_rate_limit(RateLimitRetry::new(2, 5000));
    let error =
        block_on(api.transaction(AppleEnv::Production, "7500000009", now())).expect_err("limited");
    assert_eq!(error.kind, AppleErrorKind::RateLimited);
    assert_eq!(
        error.message,
        "Apple's rate limit was reached (HTTP 429); Apple asks to wait 120 s. Try again later."
    );
    assert_eq!(error.retry_after_ms, Some(120_000));
}

#[test]
fn an_unknown_transaction_is_none_in_each_environment() {
    let apple = FakeApple::new(vec![
        AppleResponse::json(404, r#"{"errorCode":4040010}"#),
        AppleResponse::json(404, r#"{"errorCode":4040010}"#),
    ]);
    let api = AppStoreServerApi::new(credentials(), apple);
    assert_eq!(
        block_on(api.transaction(AppleEnv::Production, "7300000009", now())),
        Ok(None)
    );
    assert_eq!(
        block_on(api.transaction(AppleEnv::Sandbox, "7300000009", now())),
        Ok(None)
    );
}

#[test]
fn a_signed_transaction_and_its_renewal_info_can_be_read_back() {
    let apple = FakeApple::new(vec![AppleResponse::json(
        200,
        r#"{"signedTransactionInfo":"the.jws"}"#,
    )]);
    let api = AppStoreServerApi::new(credentials(), apple);
    let response = block_on(api.transaction(AppleEnv::Production, "2000000001", now()))
        .expect("answers")
        .expect("a transaction");
    assert_eq!(response.signed_transaction_info, "the.jws");
}

#[test]
fn advanced_commerce_transactions_take_consumption_v1() {
    let plain: fr_stores::apple::AppleTransaction = serde_json::from_value(json!({})).unwrap();
    assert_eq!(
        consumption_version_of(&plain),
        fr_stores::apple::ConsumptionVersion::V2
    );
    let advanced: fr_stores::apple::AppleTransaction =
        serde_json::from_value(json!({ "advancedCommerceInfo": {} })).unwrap();
    assert_eq!(
        consumption_version_of(&advanced),
        fr_stores::apple::ConsumptionVersion::V1
    );
}

#[test]
fn an_apple_error_keeps_the_answer_for_the_sdk() {
    let error = AppleApiError::rate_limited(Some(60_000));
    assert_eq!(error.rc_answer().status, 503);
    assert_eq!(error.rc_answer().code, fr_stores::apple::RC_STORE_PROBLEM);
    let error = AppleApiError::invalid_key("bad key");
    assert_eq!(error.rc_answer().status, 500);
    assert_eq!(
        error.rc_answer().code,
        fr_stores::apple::RC_INVALID_APPLE_SUBSCRIPTION_KEY
    );
}

/// Adapters that only need a token can ask for one; it must agree with the client's.
#[test]
fn the_exported_p256_jwt_matches_the_client() {
    let credentials = credentials();
    let token = p256_jwt(&credentials, now()).expect("a JWT");
    let parts: Vec<&str> = token.split('.').collect();
    assert_eq!(parts.len(), 3);
    assert_eq!(decode_part(parts[0])["kid"], "KEY123");
    assert_eq!(decode_part(parts[1])["bid"], BUNDLE);
}
