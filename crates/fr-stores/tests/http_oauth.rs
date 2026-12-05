//! Google service-account OAuth: the RS256 assertion, its claims, the token exchange, the cache and
//! the errors a Play caller answers. Every exchange uses a fake transport; no network is touched.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::future::Future;
use std::sync::OnceLock;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::{DateTime, Utc};
use fr_stores::google::api::{
    ANDROID_PUBLISHER_SCOPE, GoogleApiError, GoogleErrorKind, OAUTH_TOKEN_URL, ServiceAccount,
};
use fr_stores::http::{
    BIGQUERY_SCOPE, GoogleServiceAccount, GoogleTokenError, TOKEN_LIFETIME_SECONDS, TokenRequest,
    TokenResponse, TokenTransport, service_account_from_json, token_assertion, token_assertion_for,
    token_request,
};
use rand::rngs::OsRng;
use rsa::RsaPrivateKey;
use rsa::pkcs1v15::{Signature, VerifyingKey};
use rsa::pkcs8::{EncodePrivateKey, LineEnding};
use rsa::signature::Verifier;
use serde_json::{Value, json};
use sha2::Sha256;

/// 2026-09-01T12:00:00Z.
const T0: i64 = 1_788_264_000_000;
const EMAIL: &str = "play@fullrevenue-test.iam.gserviceaccount.com";

fn now(offset_seconds: i64) -> DateTime<Utc> {
    DateTime::from_timestamp_millis(T0 + offset_seconds * 1000).expect("a valid date")
}

/// One 2048-bit RSA key for the whole test binary; generation is the slow part.
fn key() -> (RsaPrivateKey, String) {
    static KEY: OnceLock<(RsaPrivateKey, String)> = OnceLock::new();
    KEY.get_or_init(|| {
        let key = RsaPrivateKey::new(&mut OsRng, 2048).expect("a generated RSA key");
        let pem = key
            .to_pkcs8_pem(LineEnding::LF)
            .expect("PKCS#8 PEM")
            .to_string();
        (key, pem)
    })
    .clone()
}

fn account(private_key: String) -> ServiceAccount {
    ServiceAccount {
        client_email: EMAIL.to_owned(),
        private_key,
        private_key_id: Some("key-1".to_owned()),
        // A key file's token_uri must never steer the exchange.
        token_uri: Some("https://attacker.invalid/token".to_owned()),
    }
}

fn test_account() -> ServiceAccount {
    account(key().1)
}

fn decode_part(part: &str) -> Value {
    let bytes = URL_SAFE_NO_PAD.decode(part).expect("base64url");
    serde_json::from_slice(&bytes).expect("JSON")
}

fn block_on<F: Future>(future: F) -> F::Output {
    let mut future = std::pin::pin!(future);
    let mut context = std::task::Context::from_waker(std::task::Waker::noop());
    match future.as_mut().poll(&mut context) {
        std::task::Poll::Ready(value) => value,
        std::task::Poll::Pending => panic!("the fake transport should be ready at once"),
    }
}

#[derive(Default)]
struct FakeTokens {
    sent: RefCell<Vec<TokenRequest>>,
    answers: RefCell<VecDeque<Result<TokenResponse, String>>>,
}

impl FakeTokens {
    fn new(answers: Vec<Result<TokenResponse, String>>) -> Self {
        Self {
            sent: RefCell::new(Vec::new()),
            answers: RefCell::new(answers.into()),
        }
    }

    fn sent(&self) -> Vec<TokenRequest> {
        self.sent.borrow().clone()
    }
}

impl TokenTransport for FakeTokens {
    fn send(&self, request: TokenRequest) -> impl Future<Output = Result<TokenResponse, String>> {
        self.sent.borrow_mut().push(request);
        let answer = self
            .answers
            .borrow_mut()
            .pop_front()
            .expect("a scripted token answer");
        async move { answer }
    }
}

fn token_answer(token: &str, expires_in: i64) -> Result<TokenResponse, String> {
    Ok(TokenResponse::json(
        200,
        json!({ "access_token": token, "expires_in": expires_in, "token_type": "Bearer" })
            .to_string(),
    ))
}

#[test]
fn the_assertion_is_rs256_and_carries_googles_claims() {
    let (private_key, pem) = key();
    let account = account(pem);
    let assertion = token_assertion(&account, now(0)).expect("an assertion");
    let parts: Vec<&str> = assertion.split('.').collect();
    assert_eq!(parts.len(), 3, "a compact JWT");

    let header = decode_part(parts[0]);
    assert_eq!(header["alg"], "RS256");
    assert_eq!(header["typ"], "JWT");
    assert_eq!(header["kid"], "key-1");

    let claims = decode_part(parts[1]);
    assert_eq!(claims["iss"], EMAIL);
    assert_eq!(claims["scope"], ANDROID_PUBLISHER_SCOPE);
    assert_eq!(claims["aud"], OAUTH_TOKEN_URL);
    assert_eq!(claims["iat"], T0 / 1000);
    assert_eq!(claims["exp"], T0 / 1000 + TOKEN_LIFETIME_SECONDS);

    let signature = URL_SAFE_NO_PAD
        .decode(parts[2])
        .expect("the signature is base64url");
    let signature = Signature::try_from(signature.as_slice()).expect("a PKCS#1 v1.5 signature");
    let verifying = VerifyingKey::<Sha256>::new(private_key.to_public_key());
    verifying
        .verify(format!("{}.{}", parts[0], parts[1]).as_bytes(), &signature)
        .expect("the RS256 signature verifies");
}

#[test]
fn the_bigquery_scope_is_asserted_and_never_shares_a_token() {
    let (_, pem) = key();
    let account = account(pem);
    let assertion = token_assertion_for(&account, BIGQUERY_SCOPE, now(0)).expect("an assertion");
    let claims = decode_part(assertion.split('.').nth(1).expect("a claims part"));
    assert_eq!(claims["scope"], BIGQUERY_SCOPE);
    assert_eq!(claims["aud"], OAUTH_TOKEN_URL);

    // A token minted for one scope is not served for the other: the cache key includes the scope.
    let transport = FakeTokens::new(vec![
        token_answer("play", 3600),
        token_answer("bigquery", 3600),
    ]);
    let oauth = GoogleServiceAccount::new(transport);
    let play = block_on(oauth.access_token(&account, now(0))).expect("play token");
    let big =
        block_on(oauth.access_token_for(&account, BIGQUERY_SCOPE, now(0))).expect("bigquery token");
    assert_eq!(play, "play");
    assert_eq!(big, "bigquery");
    assert_eq!(
        block_on(oauth.access_token(&account, now(60))).expect("cached play"),
        "play"
    );
    assert_eq!(
        block_on(oauth.access_token_for(&account, BIGQUERY_SCOPE, now(60)))
            .expect("cached bigquery"),
        "bigquery"
    );
}

#[test]
fn the_token_request_is_the_jwt_bearer_exchange_for_googles_endpoint() {
    let account = test_account();
    let assertion = token_assertion(&account, now(0)).expect("an assertion");
    let request = token_request(&assertion);

    assert_eq!(request.url, OAUTH_TOKEN_URL, "token_uri is ignored");
    assert_eq!(request.content_type(), "application/x-www-form-urlencoded");
    assert!(
        request.body.starts_with(
            "grant_type=urn%3Aietf%3Aparams%3Aoauth%3Agrant-type%3Ajwt-bearer&assertion="
        ),
        "{}",
        request.body
    );
    assert!(request.body.contains(&assertion));
}

#[test]
fn a_service_account_json_is_read_and_incomplete_keys_are_refused() {
    let (_, pem) = key();
    let raw = json!({
        "type": "service_account",
        "client_email": EMAIL,
        "private_key": pem,
        "private_key_id": "key-1",
        "token_uri": "https://oauth2.googleapis.com/token",
    })
    .to_string();
    let parsed = service_account_from_json(&raw).expect("a service account");
    assert_eq!(parsed.client_email, EMAIL);
    assert_eq!(parsed.private_key_id.as_deref(), Some("key-1"));

    let error = service_account_from_json(r#"{"client_email":"only"}"#).expect_err("no key");
    assert!(!error.is_transient());
    assert!(error.to_string().contains("private_key"));
    let error = service_account_from_json("not json").expect_err("not JSON");
    assert!(!error.is_transient());
}

#[test]
fn a_token_is_cached_until_a_minute_before_expiry() {
    let account = test_account();
    let tokens = FakeTokens::new(vec![
        token_answer("token-1", 3599),
        token_answer("token-2", 3599),
    ]);
    let oauth = GoogleServiceAccount::new(tokens);

    assert_eq!(
        block_on(oauth.access_token(&account, now(0))).expect("a token"),
        "token-1"
    );
    assert_eq!(
        block_on(oauth.access_token(&account, now(60))).expect("a token"),
        "token-1",
        "the cache answers within the lifetime"
    );
    assert_eq!(oauth.transport().sent().len(), 1);

    // expires_in 3599 → cached until t + 3539.
    assert_eq!(
        block_on(oauth.access_token(&account, now(3538))).expect("a token"),
        "token-1"
    );
    assert_eq!(oauth.transport().sent().len(), 1);
    assert_eq!(
        block_on(oauth.access_token(&account, now(3539))).expect("a token"),
        "token-2",
        "one minute before the token's end it is exchanged again"
    );
    assert_eq!(oauth.transport().sent().len(), 2);

    let sent = oauth.transport().sent();
    let first = decode_part(
        sent[0]
            .body
            .split("assertion=")
            .nth(1)
            .expect("an assertion")
            .split('.')
            .next()
            .expect("a header"),
    );
    assert_eq!(first["alg"], "RS256");
}

#[test]
fn invalidate_forces_a_fresh_exchange() {
    let account = test_account();
    let tokens = FakeTokens::new(vec![
        token_answer("token-1", 3599),
        token_answer("token-2", 3599),
    ]);
    let oauth = GoogleServiceAccount::new(tokens);
    assert_eq!(
        block_on(oauth.access_token(&account, now(0))).expect("a token"),
        "token-1"
    );
    oauth.invalidate(&account);
    assert_eq!(
        block_on(oauth.access_token(&account, now(0))).expect("a token"),
        "token-2"
    );
    assert_eq!(oauth.transport().sent().len(), 2);
}

#[test]
fn a_rotated_key_does_not_reuse_the_previous_token() {
    let (_, pem) = key();
    let first = account(pem.clone());
    let mut second = account(pem);
    second.private_key_id = Some("key-2".to_owned());
    let tokens = FakeTokens::new(vec![
        token_answer("token-1", 3599),
        token_answer("token-2", 3599),
    ]);
    let oauth = GoogleServiceAccount::new(tokens);
    assert_eq!(
        block_on(oauth.access_token(&first, now(0))).expect("a token"),
        "token-1"
    );
    assert_eq!(
        block_on(oauth.access_token(&second, now(0))).expect("a token"),
        "token-2"
    );
    assert_eq!(oauth.transport().sent().len(), 2);
}

#[test]
fn an_expired_token_is_not_cached() {
    let account = test_account();
    let tokens = FakeTokens::new(vec![
        token_answer("token-1", 30),
        token_answer("token-2", 30),
    ]);
    let oauth = GoogleServiceAccount::new(tokens);
    assert_eq!(
        block_on(oauth.access_token(&account, now(0))).expect("a token"),
        "token-1"
    );
    // 30 seconds minus the 60-second margin is already expired: nothing was cached.
    assert_eq!(oauth.cached_token(&account, now(0)), None);
    assert_eq!(
        block_on(oauth.access_token(&account, now(1))).expect("a token"),
        "token-2"
    );
}

#[test]
fn a_rejected_assertion_is_a_credentials_error() {
    let account = test_account();
    let tokens = FakeTokens::new(vec![Ok(TokenResponse::json(
        400,
        r#"{"error":"invalid_grant","error_description":"Invalid JWT Signature."}"#,
    ))]);
    let oauth = GoogleServiceAccount::new(tokens);
    let error = block_on(oauth.access_token(&account, now(0))).expect_err("rejected");
    assert!(!error.is_transient());
    assert_eq!(error.status(), 400);
    assert_eq!(error.error_code(), Some("invalid_grant"));
    assert!(error.to_string().contains("Invalid JWT Signature."));
    let api = error.to_api_error();
    assert_eq!(api.kind, GoogleErrorKind::Credentials);
    assert_eq!(api.status, 400);
    assert_eq!(api.reason.as_deref(), Some("invalid_grant"));
}

#[test]
fn a_rate_limit_and_a_network_failure_are_transient() {
    let account = test_account();
    let tokens = FakeTokens::new(vec![
        Ok(TokenResponse::json(429, r#"{"error":"rate_limit"}"#)),
        Err("timed out after 15000 ms".to_owned()),
    ]);
    let oauth = GoogleServiceAccount::new(tokens);
    let rate_limited = block_on(oauth.access_token(&account, now(0))).expect_err("429");
    assert!(rate_limited.is_transient());
    assert_eq!(rate_limited.status(), 429);
    assert_eq!(rate_limited.to_api_error().kind, GoogleErrorKind::Transient);

    let offline = block_on(oauth.access_token(&account, now(1))).expect_err("offline");
    assert!(offline.is_transient());
    assert_eq!(offline.status(), 0);
    assert!(offline.to_string().contains("could not be reached"));
}

#[test]
fn an_answer_without_a_token_is_transient() {
    let account = test_account();
    let tokens = FakeTokens::new(vec![Ok(TokenResponse::json(200, "{}"))]);
    let oauth = GoogleServiceAccount::new(tokens);
    let error = block_on(oauth.access_token(&account, now(0))).expect_err("no token");
    assert!(error.is_transient());
    assert!(error.to_string().contains("access_token"));
}

#[test]
fn a_missing_client_email_is_a_credentials_error() {
    let mut account = test_account();
    account.client_email.clear();
    let error = token_assertion(&account, now(0)).expect_err("no client_email");
    assert!(!error.is_transient());
    assert!(error.to_string().contains("client_email"));
}

#[test]
fn an_unreadable_private_key_is_a_credentials_error() {
    let account =
        account("-----BEGIN PRIVATE KEY-----\nnot-a-key\n-----END PRIVATE KEY-----".into());
    let tokens = FakeTokens::new(Vec::new());
    let oauth = GoogleServiceAccount::new(tokens);
    let error = block_on(oauth.access_token(&account, now(0))).expect_err("a bad key");
    assert!(!error.is_transient());
    assert!(error.to_string().contains("private_key"));
    assert!(
        oauth.transport().sent().is_empty(),
        "no assertion was exchanged"
    );
}

#[test]
fn play_access_carries_the_token_the_play_client_takes() {
    let account = test_account();
    let tokens = FakeTokens::new(vec![token_answer("ya29.play", 3599)]);
    let oauth = GoogleServiceAccount::new(tokens);
    let access =
        block_on(oauth.play_access(&account, "com.example.scanner", now(0))).expect("play access");
    assert_eq!(access.package_name, "com.example.scanner");
    assert_eq!(access.access_token, "ya29.play");
    let auth = access.auth();
    assert_eq!(auth.package_name, "com.example.scanner");
    assert_eq!(auth.access_token, "ya29.play");

    // The Play client's errors and the SDK's answer keep the OAuth distinction.
    let transient = GoogleTokenError::transient(0, "offline").to_api_error();
    assert_eq!(transient.kind, GoogleErrorKind::Transient);
    let credentials = GoogleTokenError::credentials(401, None, "bad key").to_api_error();
    assert_eq!(credentials.kind, GoogleErrorKind::Credentials);
    let _: GoogleApiError = credentials;
}
