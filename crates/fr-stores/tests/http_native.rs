//! The native `reqwest` adapters against a local fake store: headers, bodies, statuses, the Apple
//! `Retry-After`, redirects and timeouts. No real store is called.

mod support;

use std::time::Duration;

use fr_stores::apple::{AppleMethod, AppleRequest, AppleTransport};
use fr_stores::google::api::PlayMethod;
use fr_stores::google::{PlayRequest, PlayTransport};
use fr_stores::http::{
    AppleHttp, AppleTokenCache, GoogleServiceAccount, PlayHttp, REQUEST_TIMEOUT_SECONDS,
    StripeHttp, TokenHttp, TokenRequest, TokenTransport,
};
use fr_stores::stripe::{BILLING_API_VERSION, StripeMethod, StripeRequest, StripeTransport};
use support::http::{FakeServer, ScriptedResponse, start};

#[test]
fn the_native_token_sources_are_thread_safe() {
    // A native server holds one token source across handlers; the cache must travel between
    // threads, unlike the wasm `RefCell` one.
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<GoogleServiceAccount<TokenHttp>>();
    assert_send_sync::<AppleTokenCache>();
    assert_send_sync::<AppleHttp>();
}

fn apple_get(url: String, token: &str) -> AppleRequest {
    AppleRequest {
        method: AppleMethod::Get,
        url,
        bearer_token: token.to_owned(),
        body: None,
    }
}

#[tokio::test]
async fn the_timeout_is_the_type_scripts_fifteen_seconds() {
    assert_eq!(REQUEST_TIMEOUT_SECONDS, 15);
    assert_eq!(
        AppleHttp::new().expect("a client").timeout(),
        Duration::from_secs(15)
    );
    assert_eq!(
        PlayHttp::new().expect("a client").timeout(),
        Duration::from_secs(15)
    );
    assert_eq!(
        StripeHttp::new().expect("a client").timeout(),
        Duration::from_secs(15)
    );
}

#[tokio::test]
async fn an_apple_get_sends_the_bearer_and_keeps_retry_after() {
    let server = start(vec![
        ScriptedResponse::json(429, r#"{"errorCode":4290000}"#).header("retry-after", "2"),
    ])
    .await;
    let response = AppleHttp::new()
        .expect("a client")
        .send(apple_get(
            format!("{}/inApps/v1/transactions/2000000001", server.url),
            "a-signed-jwt",
        ))
        .await
        .expect("an answer");

    assert_eq!(response.status, 429);
    assert_eq!(response.body, r#"{"errorCode":4290000}"#);
    assert_eq!(response.retry_after.as_deref(), Some("2"));

    let request = server.request();
    assert_eq!(request.method, "GET");
    assert_eq!(request.uri, "/inApps/v1/transactions/2000000001");
    assert_eq!(request.header("authorization"), Some("Bearer a-signed-jwt"));
    assert_eq!(request.header("accept"), Some("application/json"));
    assert_eq!(
        request.header("content-type"),
        None,
        "a bodiless GET has no content type"
    );
    assert!(request.body.is_empty());
}

#[tokio::test]
async fn an_apple_put_sends_a_json_body() {
    let server = start(vec![ScriptedResponse::json(202, "")]).await;
    let response = AppleHttp::new()
        .expect("a client")
        .send(AppleRequest {
            method: AppleMethod::Put,
            url: format!("{}/inApps/v2/transactions/consumption/1", server.url),
            bearer_token: "jwt".to_owned(),
            body: Some(r#"{"customerConsented":true}"#.to_owned()),
        })
        .await
        .expect("an answer");

    assert_eq!(response.status, 202);
    assert_eq!(response.body, "");
    let request = server.request();
    assert_eq!(request.method, "PUT");
    assert_eq!(request.header("content-type"), Some("application/json"));
    assert_eq!(request.body, r#"{"customerConsented":true}"#);
}

#[tokio::test]
async fn a_play_post_keeps_the_empty_json_body_the_client_sends() {
    let server = start(vec![ScriptedResponse::json(200, "{}")]).await;
    let response = PlayHttp::new()
        .expect("a client")
        .send(PlayRequest {
            method: PlayMethod::Post,
            url: format!(
                "{}/androidpublisher/v3/applications/a/purchases/b/acknowledge",
                server.url
            ),
            access_token: "ya29.token".to_owned(),
            body: Some(String::new()),
        })
        .await
        .expect("an answer");

    assert_eq!(response.status, 200);
    let request = server.request();
    assert_eq!(request.method, "POST");
    assert_eq!(request.header("authorization"), Some("Bearer ya29.token"));
    assert_eq!(request.header("content-type"), Some("application/json"));
    assert!(request.body.is_empty());
}

#[tokio::test]
async fn a_play_get_has_no_content_type() {
    let server = start(vec![ScriptedResponse::json(
        200,
        r#"{"subscriptionState":"SUBSCRIPTION_STATE_ACTIVE"}"#,
    )])
    .await;
    PlayHttp::new()
        .expect("a client")
        .send(PlayRequest {
            method: PlayMethod::Get,
            url: format!(
                "{}/androidpublisher/v3/applications/a/purchases/subscriptionsv2/tokens/t",
                server.url
            ),
            access_token: "ya29.token".to_owned(),
            body: None,
        })
        .await
        .expect("an answer");
    let request = server.request();
    assert_eq!(request.header("content-type"), None);
    assert!(request.body.is_empty());
}

#[tokio::test]
async fn stripe_forwards_every_header_its_request_builder_shapes() {
    let server = start(vec![ScriptedResponse::json(200, r#"{"id":"re_1"}"#)]).await;
    let response = StripeHttp::new()
        .expect("a client")
        .send(StripeRequest {
            method: StripeMethod::Post,
            url: format!("{}/v1/refunds", server.url),
            secret_key: "sk_test_secret".to_owned(),
            account: Some("acct_1Connected".to_owned()),
            idempotency_key: Some("idem-1".to_owned()),
            api_version: Some(BILLING_API_VERSION.to_owned()),
            body: Some("amount=100&reason=requested_by_customer".to_owned()),
        })
        .await
        .expect("an answer");

    assert_eq!(response.status, 200);
    assert_eq!(response.body, r#"{"id":"re_1"}"#);
    let request = server.request();
    assert_eq!(request.method, "POST");
    assert_eq!(
        request.header("authorization"),
        Some("Bearer sk_test_secret")
    );
    assert_eq!(
        request.header("content-type"),
        Some("application/x-www-form-urlencoded")
    );
    assert_eq!(request.header("stripe-account"), Some("acct_1Connected"));
    assert_eq!(request.header("idempotency-key"), Some("idem-1"));
    assert_eq!(request.header("stripe-version"), Some(BILLING_API_VERSION));
    assert_eq!(request.body, "amount=100&reason=requested_by_customer");
}

#[tokio::test]
async fn a_redirect_is_reported_and_never_followed() {
    let server = start(vec![
        ScriptedResponse::json(302, "").header("location", "https://example.invalid/elsewhere"),
        ScriptedResponse::json(200, r#"{"followed":true}"#),
    ])
    .await;
    let response = AppleHttp::new()
        .expect("a client")
        .send(apple_get(format!("{}/moved", server.url), "jwt"))
        .await
        .expect("the 3xx is the answer");

    assert_eq!(response.status, 302);
    assert_eq!(server.requests().len(), 1, "no second request was made");
}

#[tokio::test]
async fn a_hung_store_times_out_as_a_transport_error() {
    let server = start(vec![
        ScriptedResponse::json(200, "{}").delayed(Duration::from_secs(2)),
    ])
    .await;
    let error = AppleHttp::with_timeout(Duration::from_millis(80))
        .expect("a client")
        .send(apple_get(format!("{}/slow", server.url), "jwt"))
        .await
        .expect_err("the request times out");
    assert!(error.contains("timed out"), "{error}");
}

#[tokio::test]
async fn an_unreachable_host_is_a_transport_error() {
    // Bind and release a port so nothing listens on it: connection refused, not a DNS wait.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("a local port");
    let address = listener.local_addr().expect("an address");
    drop(listener);

    let error = PlayHttp::new()
        .expect("a client")
        .send(PlayRequest {
            method: PlayMethod::Get,
            url: format!("http://{address}/androidpublisher/v3/applications/a"),
            access_token: "token".to_owned(),
            body: None,
        })
        .await
        .expect_err("the connection is refused");
    assert!(!error.is_empty());
}

#[tokio::test]
async fn a_server_error_is_returned_for_the_client_to_classify() {
    let server = start(vec![ScriptedResponse::json(
        503,
        r#"{"error":{"code":503,"message":"backend"}}"#,
    )])
    .await;
    let response = PlayHttp::new()
        .expect("a client")
        .send(PlayRequest {
            method: PlayMethod::Get,
            url: format!("{}/unavailable", server.url),
            access_token: "token".to_owned(),
            body: None,
        })
        .await
        .expect("the 5xx is the answer");
    assert_eq!(response.status, 503);
    assert!(response.body.contains("backend"));
}

#[tokio::test]
async fn the_token_transport_posts_the_form_body() {
    let server = start(vec![ScriptedResponse::json(
        200,
        r#"{"access_token":"ya29.token","expires_in":3599,"token_type":"Bearer"}"#,
    )])
    .await;
    let response = TokenHttp::new()
        .expect("a client")
        .send(TokenRequest {
            url: format!("{}/token", server.url),
            body: "grant_type=urn%3Aietf%3Aparams%3Aoauth%3Agrant-type%3Ajwt-bearer&assertion=abc.def.ghi"
                .to_owned(),
        })
        .await
        .expect("an answer");

    assert_eq!(response.status, 200);
    assert!(response.body.contains("ya29.token"));
    let request = server.request();
    assert_eq!(request.method, "POST");
    assert_eq!(
        request.header("content-type"),
        Some("application/x-www-form-urlencoded")
    );
    assert_eq!(
        request.body,
        "grant_type=urn%3Aietf%3Aparams%3Aoauth%3Agrant-type%3Ajwt-bearer&assertion=abc.def.ghi"
    );
}

#[tokio::test]
async fn the_fake_server_records_what_it_answered() {
    // Guards the harness itself: an unscripted answer is an empty 200.
    let server: FakeServer = start(Vec::new()).await;
    let response = AppleHttp::new()
        .expect("a client")
        .send(apple_get(format!("{}/unscripted", server.url), "jwt"))
        .await
        .expect("an answer");
    assert_eq!(response.status, 200);
    assert_eq!(response.body, "{}");
}
