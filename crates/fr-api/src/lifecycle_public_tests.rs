//! The public lifecycle pages, the Intercom canvas and the pay host's own paths, against a real
//! database ([`TestDb`]: a temp SQLite file with the generated schema), seeded with [`PAY_SEED`]
//! plus [`SEED`].
//!
//! What it proves, with exact statuses and bodies:
//! - `GET /v1/recovery/l|done|c|p|u/{token}`: the store redirects (303), the pages, 404s on a bad
//!   token, the recovered and lost cases, the one-time portal link (shown, spent once, already
//!   used, expired);
//! - `GET/POST /v1/winback/c|o|u/{token}`: the 302 to the offer, the tracking pixel, the
//!   unsubscribe page and its POST, and the test-email token that changes nothing;
//! - `POST /v1/retention/apple/{app_id}`: the 404 for a missing or non-App-Store app, the missing
//!   payload and the invalid JWS (Apple's chain cannot be forged, so the signed answer itself is
//!   covered by `fr-stores`' JWS tests);
//! - `POST /v1/support/intercom/{project_id}/canvas`: 404 without a connection, 401 without or
//!   with a wrong signature, 400 for a body that is not JSON, and the canvas components for a
//!   customer found by `external_id` and for an unknown contact;
//! - the pay host's paths (`/api/checkout`, `/api/discount`, `/api/events`, `/r/{token}`,
//!   `/{project}/_/success|cancel`, `/{project}/{slug}[/success]`): a real Stripe session through
//!   the fake gateway — the same engine the `/pay` routes use — and the 404/410 pages.

use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::Body;
use chrono::{DateTime, Utc};
use hmac::{Hmac, Mac};
use http::{Method, Request, StatusCode};
use serde_json::{Value, json};
use sha2::Sha256;
use tower::ServiceExt;

use crate::AppState;
use crate::state::{MailFuture, Mailer, OutgoingMail};
use crate::stripe_client::{StripeFuture, StripeGateway};
use fr_db::Client;
use fr_db::Executor;
use fr_stores::stripe::{StripeRequest, StripeResponse};
use fr_test_support::{TestDb, connect_ready};

const NOW: &str = "2026-09-01T12:00:00Z";
const HOST: &str = "api.example.test";
/// The hosted-page fixture (`tests/web_checkout_seed.sql`): the `scanner` purchase link, the
/// `SPRING` discount code and the published quiz funnel reused by the pay-host checks.
const PAY_SEED: &str = include_str!("../tests/sqlite/web_checkout_seed.sql");
/// The lifecycle fixture of this suite.
const SEED: &str = include_str!("../tests/sqlite/lifecycle_public_seed.sql");
const INTERCOM_SECRET: &str = "intercom-test-secret";

/// The instant the page writes, as the database's text form. Postgres renders a `timestamptz` as
/// `2026-09-01 12:00:00+00`; SQLite stores the ISO-8601 text the driver writes, so the `::text`
/// read (stripped by the dialect layer) comes back as `2026-09-01T12:00:00.000Z`.
const TOUCHED_AT_TEXT: &str = "2026-09-01T12:00:00.000Z";

fn ts(value: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(value)
        .unwrap_or_else(|error| panic!("{value}: {error}"))
        .with_timezone(&Utc)
}

#[derive(Default)]
struct FakeMailer {
    sent: Mutex<Vec<OutgoingMail>>,
}

impl Mailer for FakeMailer {
    fn send<'a>(&'a self, mail: OutgoingMail) -> MailFuture<'a> {
        self.sent.lock().unwrap().push(mail);
        Box::pin(async move { Ok(true) })
    }
}

/// The one Stripe call the checks need: `POST /v1/checkout/sessions` answers an open session.
struct FakeStripe;

impl StripeGateway for FakeStripe {
    fn send<'a>(&'a self, request: StripeRequest) -> StripeFuture<'a> {
        Box::pin(async move {
            let path = request
                .url
                .strip_prefix("https://api.stripe.com")
                .unwrap_or(&request.url)
                .split('?')
                .next()
                .unwrap_or("");
            if request.method == fr_stores::stripe::StripeMethod::Post
                && path == "/v1/checkout/sessions"
            {
                return Ok(StripeResponse::json(
                    200,
                    json!({
                        "id": "cs_test_public",
                        "object": "checkout.session",
                        "mode": "payment",
                        "status": "open",
                        "livemode": false,
                        "url": "https://checkout.stripe.com/c/pay/cs_test_public",
                    })
                    .to_string(),
                ));
            }
            Ok(StripeResponse::json(404, "{}"))
        })
    }
}

// ---- HTTP helpers ----------------------------------------------------------------------------

struct Answer {
    status: StatusCode,
    headers: http::HeaderMap,
    text: String,
    body: Value,
}

async fn send_raw(
    router: &Router,
    method: Method,
    path: &str,
    body: Option<(&str, Vec<u8>)>,
    headers: &[(String, String)],
) -> Answer {
    let mut request = Request::builder()
        .method(method)
        .uri(path)
        .header(http::header::HOST, HOST);
    for (name, value) in headers {
        request = request.header(name.as_str(), value.as_str());
    }
    let payload = match body {
        Some((content_type, bytes)) => {
            request = request.header(http::header::CONTENT_TYPE, content_type);
            Body::from(bytes)
        }
        None => Body::empty(),
    };
    let response = router
        .clone()
        .oneshot(request.body(payload).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = axum::body::to_bytes(response.into_body(), 8 * 1024 * 1024)
        .await
        .unwrap();
    let text = String::from_utf8_lossy(&bytes).into_owned();
    let body = serde_json::from_str(&text).unwrap_or(Value::Null);
    Answer {
        status,
        headers,
        text,
        body,
    }
}

async fn get(router: &Router, path: &str) -> Answer {
    send_raw(router, Method::GET, path, None, &[]).await
}

async fn post_empty(router: &Router, path: &str) -> Answer {
    send_raw(router, Method::POST, path, None, &[]).await
}

async fn post_json(router: &Router, path: &str, body: Value) -> Answer {
    send_raw(
        router,
        Method::POST,
        path,
        Some(("application/json", serde_json::to_vec(&body).expect("body"))),
        &[],
    )
    .await
}

async fn post_signed(router: &Router, path: &str, body: &str, signature: Option<&str>) -> Answer {
    let headers: Vec<(String, String)> = signature
        .map(|signature| vec![("x-body-signature".to_owned(), signature.to_owned())])
        .unwrap_or_default();
    send_raw(
        router,
        Method::POST,
        path,
        Some(("application/json", body.as_bytes().to_vec())),
        &headers,
    )
    .await
}

fn location(answer: &Answer) -> Option<&str> {
    answer
        .headers
        .get(http::header::LOCATION)
        .and_then(|value| value.to_str().ok())
}

fn hmac_hex(secret: &str, body: &str) -> String {
    let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).expect("hmac");
    mac.update(body.as_bytes());
    mac.finalize()
        .into_bytes()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

async fn column(db: &Client, sql: &str, id: &str) -> Option<String> {
    db.query_opt(sql, &[&id])
        .await
        .ok()
        .flatten()
        .and_then(|row| row.get::<_, Option<String>>(0))
}

// ---- The test --------------------------------------------------------------------------------

#[tokio::test]
async fn public_pages_match_the_typescript() {
    let database = TestDb::start(PAY_SEED).await;
    let url = database.url();
    let client = connect_ready(&url).await;
    client
        .batch_execute(SEED)
        .await
        .expect("seed the lifecycle fixture");
    drop(client);

    let now = ts(NOW);
    let mailer = Arc::new(FakeMailer::default());
    let mail: Arc<dyn Mailer> = mailer.clone();
    let gateway: Arc<dyn StripeGateway> = Arc::new(FakeStripe);
    let router = crate::router_with_state(
        AppState::with_clock(&url, now)
            .with_pay_url(Some("http://localhost/pay".to_owned()))
            .with_stripe_gateway(gateway)
            .with_mailer(mail),
    );
    let db = connect_ready(&url).await;

    // ---- Recovery: the emailed link, the store redirect and the Customer Center link ----

    // An App Store case redirects to Apple's account page and counts the click.
    let apple = get(&router, "/v1/recovery/l/recovery_open_token_0001").await;
    assert_eq!(apple.status, StatusCode::SEE_OTHER, "{}", apple.text);
    assert_eq!(
        location(&apple),
        Some("https://apps.apple.com/account/billing")
    );
    assert_eq!(
        column(
            &db,
            "select clicked_at::text from recovery_cases where id = $1",
            "rcv_open"
        )
        .await
        .as_deref(),
        Some(TOUCHED_AT_TEXT)
    );

    // The Play Store case builds the store URL from the product id and the app's bundle id.
    let play = get(&router, "/v1/recovery/l/recovery_play_token_0002").await;
    assert_eq!(play.status, StatusCode::SEE_OTHER);
    assert_eq!(
        location(&play),
        Some(
            "https://play.google.com/store/account/subscriptions?sku=com.life.pro&package=com.life.app.android"
        )
    );

    // The Test Store case is a page, not a redirect.
    let test_store = get(&router, "/v1/recovery/l/recovery_test_token_0003").await;
    assert_eq!(test_store.status, StatusCode::OK);
    assert!(
        test_store.text.contains("<h1>This is a test purchase</h1>"),
        "{}",
        test_store.text
    );

    // A recovered case says the payment went through; a closed Stripe case says the link expired.
    let recovered = get(&router, "/v1/recovery/l/recovery_recovered_token_04").await;
    assert_eq!(recovered.status, StatusCode::OK);
    assert!(
        recovered
            .text
            .contains("<h1>Your payment went through</h1>"),
        "{}",
        recovered.text
    );
    let lost = get(&router, "/v1/recovery/l/recovery_lost_token_000005").await;
    assert_eq!(lost.status, StatusCode::OK);
    assert!(
        lost.text.contains("<h1>This link has expired</h1>"),
        "{}",
        lost.text
    );

    // A token that matches no case, or has the wrong shape, is a 404 page.
    for token in [
        "recovery_unknown_token_999",
        "short",
        "recovery.token.with.dots.0001",
    ] {
        let answer = get(&router, &format!("/v1/recovery/l/{token}")).await;
        assert_eq!(answer.status, StatusCode::NOT_FOUND, "{token}");
        assert!(
            answer.text.contains("<h1>Link not found</h1>"),
            "{}",
            answer.text
        );
    }

    // The return page: 200 for a case, 404 for an unknown token.
    let done = get(&router, "/v1/recovery/done/recovery_open_token_0001").await;
    assert_eq!(done.status, StatusCode::OK);
    assert!(done.text.contains("<h1>Thank you</h1>"), "{}", done.text);
    assert_eq!(
        get(&router, "/v1/recovery/done/recovery_unknown_token_999")
            .await
            .status,
        StatusCode::NOT_FOUND
    );

    // The Customer Center link of a store case redirects; of a Stripe case it offers to email a
    // link; of a recovered case it says the payment went through.
    let center = get(&router, "/v1/recovery/c/center_open_token_0000001").await;
    assert_eq!(center.status, StatusCode::SEE_OTHER);
    assert_eq!(
        location(&center),
        Some("https://apps.apple.com/account/billing")
    );
    let center_stripe = get(&router, "/v1/recovery/c/center_stripe_token_000006").await;
    assert_eq!(center_stripe.status, StatusCode::OK);
    assert!(
        center_stripe
            .text
            .contains("<h1>We&#39;ll email you a secure link</h1>"),
        "{}",
        center_stripe.text
    );
    assert!(
        center_stripe.text.contains(
            "<form method=\"post\"><button type=\"submit\">Email me the link</button></form>"
        ),
        "{}",
        center_stripe.text
    );
    let center_recovered = get(&router, "/v1/recovery/c/center_recovered_token_004").await;
    assert!(
        center_recovered
            .text
            .contains("<h1>Your payment went through</h1>")
    );
    let center_unknown = get(&router, "/v1/recovery/c/center_unknown_token_00000").await;
    assert_eq!(center_unknown.status, StatusCode::NOT_FOUND);

    // POST on the Customer Center link sends the one-time email for an open Stripe case.
    let sent = post_empty(&router, "/v1/recovery/c/center_stripe_token_000006").await;
    assert_eq!(sent.status, StatusCode::OK, "{}", sent.text);
    assert!(
        sent.text.contains("<h1>Check your email</h1>"),
        "{}",
        sent.text
    );
    let mails = mailer.sent.lock().unwrap().clone();
    assert_eq!(mails.len(), 1);
    assert_eq!(mails[0].to, "ana@example.com");
    assert!(
        mails[0].text.contains("/v1/recovery/p/"),
        "{}",
        mails[0].text
    );
    assert!(
        mails[0]
            .text
            .contains("/v1/recovery/u/recovery_stripe_token_0006"),
        "{}",
        mails[0].text
    );
    let stored: i64 = db
        .query_one(
            "select count(*) from recovery_portal_links where case_id = 'rcv_stripe'",
            &[],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(stored, 1);

    // The one-time portal link: shown without spending it, spent once, then "already used".
    let shown = get(&router, "/v1/recovery/p/portal_live_token_0000001").await;
    assert_eq!(shown.status, StatusCode::OK);
    assert!(
        shown.text.contains("<h1>Update your payment method</h1>"),
        "{}",
        shown.text
    );
    assert!(
        shown.text.contains("Update payment method</button>"),
        "{}",
        shown.text
    );
    let used_at = column(
        &db,
        "select used_at::text from recovery_portal_links where id = $1",
        "rpl_live",
    )
    .await;
    assert_eq!(used_at, None, "a GET must not spend the link");

    // The case behind the link is a Test Store purchase: the destination is a page, not a redirect.
    let spent = post_empty(&router, "/v1/recovery/p/portal_live_token_0000001").await;
    assert_eq!(spent.status, StatusCode::OK, "{}", spent.text);
    assert!(
        spent.text.contains("<h1>This is a test purchase</h1>"),
        "{}",
        spent.text
    );
    assert_eq!(
        column(
            &db,
            "select used_at::text from recovery_portal_links where id = $1",
            "rpl_live"
        )
        .await
        .as_deref(),
        Some(TOUCHED_AT_TEXT)
    );
    let again = post_empty(&router, "/v1/recovery/p/portal_live_token_0000001").await;
    assert_eq!(again.status, StatusCode::OK);
    assert!(
        again.text.contains("<h1>This link was already used</h1>"),
        "{}",
        again.text
    );

    // An expired link and an unknown one.
    let stale = get(&router, "/v1/recovery/p/portal_stale_token_000003").await;
    assert_eq!(stale.status, StatusCode::OK);
    assert!(
        stale.text.contains("<h1>This link has expired</h1>"),
        "{}",
        stale.text
    );
    let unknown = get(&router, "/v1/recovery/p/portal_unknown_token_0009").await;
    assert_eq!(unknown.status, StatusCode::NOT_FOUND);
    assert!(unknown.text.contains("<h1>Link not found</h1>"));

    // Unsubscribe: a GET changes nothing, the POST suppresses the address and stops the case.
    let show = get(&router, "/v1/recovery/u/recovery_open_token_0001").await;
    assert_eq!(show.status, StatusCode::OK);
    assert!(
        show.text
            .contains("Stop emails about failed payments to ana@example.com."),
        "{}",
        show.text
    );
    let stop = post_empty(&router, "/v1/recovery/u/recovery_open_token_0001").await;
    assert_eq!(stop.status, StatusCode::OK);
    assert!(
        stop.text.contains("<h1>You are unsubscribed</h1>"),
        "{}",
        stop.text
    );
    assert!(
        stop.text
            .contains("ana@example.com will get no more of these emails."),
        "{}",
        stop.text
    );
    let suppressed: i64 = db
        .query_one(
            "select count(*) from email_suppressions where project_id = 'proj_life' \
             and email = 'ana@example.com'",
            &[],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(suppressed, 1);
    let after = get(&router, "/v1/recovery/u/recovery_open_token_0001").await;
    assert!(
        after.text.contains("<h1>You are unsubscribed</h1>"),
        "{}",
        after.text
    );
    // The test-email token changes nothing at all.
    let preview = post_empty(&router, "/v1/recovery/u/test-email-preview-token").await;
    assert_eq!(preview.status, StatusCode::OK);
    assert!(
        preview.text.contains("<h1>This was a test email</h1>"),
        "{}",
        preview.text
    );

    // ---- Win-back links ------------------------------------------------------------------

    let click = get(&router, "/v1/winback/c/winback_fresh_token_00001").await;
    assert_eq!(click.status, StatusCode::FOUND);
    assert_eq!(
        location(&click),
        Some("https://life.example/offer?utm=winback")
    );
    assert_eq!(
        column(
            &db,
            "select clicked_at::text from winback_sends where id = $1",
            "wbs_fresh"
        )
        .await
        .as_deref(),
        Some(TOUCHED_AT_TEXT)
    );
    let opened = column(
        &db,
        "select opened_at::text from winback_sends where id = $1",
        "wbs_fresh",
    )
    .await;
    assert_eq!(opened.as_deref(), Some(TOUCHED_AT_TEXT));
    let no_click = get(&router, "/v1/winback/c/winback_unknown_token_001").await;
    assert_eq!(no_click.status, StatusCode::NOT_FOUND);
    assert!(
        no_click.text.contains("<h1>This link has expired</h1>"),
        "{}",
        no_click.text
    );

    let pixel = get(&router, "/v1/winback/o/winback_done_token_000002").await;
    assert_eq!(pixel.status, StatusCode::OK);
    assert_eq!(
        pixel
            .headers
            .get(http::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok()),
        Some("image/gif")
    );
    assert_eq!(
        pixel
            .headers
            .get(http::header::CACHE_CONTROL)
            .and_then(|value| value.to_str().ok()),
        Some("no-store, max-age=0")
    );
    // The body is binary: it is read lossily above, so only its header is checked here.
    assert!(pixel.text.starts_with("GIF89a"), "{:?}", pixel.text);

    let unsubscribe = get(&router, "/v1/winback/u/winback_fresh_token_00001").await;
    assert_eq!(unsubscribe.status, StatusCode::OK);
    assert!(
        unsubscribe
            .text
            .contains("Stop offers like this one to ben@example.com."),
        "{}",
        unsubscribe.text
    );
    let confirmed = post_empty(&router, "/v1/winback/u/winback_fresh_token_00001").await;
    assert_eq!(confirmed.status, StatusCode::OK);
    assert!(
        confirmed
            .text
            .contains("ben@example.com will get no more of these emails."),
        "{}",
        confirmed.text
    );
    let suppressed: i64 = db
        .query_one(
            "select count(*) from email_suppressions where project_id = 'proj_life' \
             and email = 'ben@example.com'",
            &[],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(suppressed, 1);
    let already = get(&router, "/v1/winback/u/winback_done_token_000002").await;
    assert!(
        already.text.contains("<h1>You are unsubscribed</h1>"),
        "{}",
        already.text
    );
    assert_eq!(
        get(&router, "/v1/winback/u/winback_unknown_token_001")
            .await
            .status,
        StatusCode::NOT_FOUND
    );

    // ---- Apple's real-time retention message ---------------------------------------------

    let unknown = post_json(&router, "/v1/retention/apple/app_missing", json!({})).await;
    assert_eq!(unknown.status, StatusCode::NOT_FOUND);
    assert_eq!(unknown.body, json!({"error": "Unknown App Store app."}));
    // The Stripe app is not an App Store app.
    let wrong_type = post_json(
        &router,
        "/v1/retention/apple/app_life_stripe",
        json!({"signedPayload": "x"}),
    )
    .await;
    assert_eq!(wrong_type.status, StatusCode::NOT_FOUND);
    assert_eq!(wrong_type.body, json!({"error": "Unknown App Store app."}));

    let missing = post_json(&router, "/v1/retention/apple/app_life_ios", json!({})).await;
    assert_eq!(missing.status, StatusCode::BAD_REQUEST);
    assert_eq!(missing.body, json!({"error": "signedPayload is missing."}));

    let invalid = post_json(
        &router,
        "/v1/retention/apple/app_life_ios",
        json!({"signedPayload": "not-a-jws"}),
    )
    .await;
    assert_eq!(invalid.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        invalid.body,
        json!({"error": "The signed payload is not valid: Not a JWS."})
    );

    // ---- Intercom Canvas Kit -------------------------------------------------------------

    let offline = post_signed(
        &router,
        "/v1/support/intercom/proj_silent/canvas",
        "{}",
        Some("x"),
    )
    .await;
    assert_eq!(offline.status, StatusCode::NOT_FOUND);
    assert_eq!(
        offline.body,
        json!({"error": "Intercom is not connected to this project."})
    );
    let unsigned = post_signed(&router, "/v1/support/intercom/proj_life/canvas", "{}", None).await;
    assert_eq!(unsigned.status, StatusCode::UNAUTHORIZED);
    assert_eq!(unsigned.body, json!({"error": "Missing signature."}));
    let wrong = post_signed(
        &router,
        "/v1/support/intercom/proj_life/canvas",
        "{}",
        Some(&"0".repeat(64)),
    )
    .await;
    assert_eq!(wrong.status, StatusCode::UNAUTHORIZED);
    assert_eq!(wrong.body, json!({"error": "The signature is not valid."}));

    let body = json!({"contact": {"external_id": "ana", "email": "ana@example.com"}}).to_string();
    let signature = hmac_hex(INTERCOM_SECRET, &body);
    let canvas = post_signed(
        &router,
        "/v1/support/intercom/proj_life/canvas",
        &body,
        Some(&signature),
    )
    .await;
    assert_eq!(canvas.status, StatusCode::OK, "{}", canvas.text);
    let components = &canvas.body["canvas"]["content"]["components"];
    assert_eq!(
        components[0],
        json!({"type": "text", "text": "FullRevenue", "style": "header"})
    );
    assert_eq!(components[1]["type"], "data-table");
    let rows = components[1]["items"].as_array().expect("rows");
    let app_user_id = rows
        .iter()
        .find(|row| row["field"] == "App user ID")
        .expect("app user id row");
    assert_eq!(app_user_id["value"], "ana");
    let since = rows
        .iter()
        .find(|row| row["field"] == "Customer since")
        .expect("customer since row");
    assert_eq!(since["value"], "2026-01-10");
    assert_eq!(components[2], json!({"type": "divider"}));
    assert_eq!(
        components[3],
        json!({
            "type": "button",
            "id": "open-fullrevenue",
            "label": "Open in FullRevenue",
            "style": "secondary",
            "action": {"type": "url", "url": format!("http://{HOST}/projects/proj_life/customers/ana")},
        })
    );
    // The delivery is recorded on the connection.
    let delivered = column(
        &db,
        "select last_delivered_at::text from integrations where id = $1",
        "int_intercom",
    )
    .await;
    assert_eq!(delivered.as_deref(), Some(TOUCHED_AT_TEXT));

    // An unknown contact gets the muted "no customer" canvas, and the body must be JSON.
    let nobody = json!({"contact": {"external_id": "nobody"}}).to_string();
    let signature = hmac_hex(INTERCOM_SECRET, &nobody);
    let empty = post_signed(
        &router,
        "/v1/support/intercom/proj_life/canvas",
        &nobody,
        Some(&signature),
    )
    .await;
    assert_eq!(empty.status, StatusCode::OK);
    assert_eq!(
        empty.body["canvas"]["content"]["components"][1],
        json!({"type": "text", "text": "No customer with nobody in FullRevenue.", "style": "muted"})
    );
    let broken = "not json";
    let signature = hmac_hex(INTERCOM_SECRET, broken);
    let refused = post_signed(
        &router,
        "/v1/support/intercom/proj_life/canvas",
        broken,
        Some(&signature),
    )
    .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    assert_eq!(refused.body, json!({"error": "The body is not JSON."}));

    // ---- The pay host's own paths -------------------------------------------------------

    // A purchase link page and its two refusals.
    let page = get(&router, "/scanner/spring-sale").await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.text);
    assert!(page.text.contains("Go Pro on the web"), "{}", page.text);
    assert_eq!(
        get(&router, "/scanner/nope").await.status,
        StatusCode::NOT_FOUND
    );
    let expired = get(&router, "/scanner/old-sale").await;
    assert_eq!(expired.status, StatusCode::GONE);
    assert!(
        expired.text.contains("This link has expired"),
        "{}",
        expired.text
    );

    // The redemption link of an unknown token.
    let redemption = get(&router, "/r/frrt_unknown0000000000000000").await;
    assert_eq!(redemption.status, StatusCode::NOT_FOUND);
    assert!(
        redemption.text.contains("This link is not valid"),
        "{}",
        redemption.text
    );
    // A token with the wrong shape never reaches the database.
    assert_eq!(get(&router, "/r/nope").await.status, StatusCode::NOT_FOUND);

    // A real checkout session through the same engine the `/pay` routes use.
    let started = post_json(
        &router,
        "/api/checkout",
        json!({"project": "scanner", "slug": "spring-sale", "package": "$rc_lifetime", "email": "buyer@example.com"}),
    )
    .await;
    assert_eq!(started.status, StatusCode::OK, "{}", started.text);
    assert_eq!(
        started.body["url"],
        json!("https://checkout.stripe.com/c/pay/cs_test_public")
    );
    let checkout_id = started.body["checkout_id"].as_str().expect("checkout id");
    assert!(checkout_id.starts_with("wco_"), "{checkout_id}");
    let row = db
        .query_one(
            "select project_id, package_id, app_id from web_checkouts where id = $1",
            &[&checkout_id],
        )
        .await
        .expect("the checkout row");
    assert_eq!(row.get::<_, String>("project_id"), "proj_checkout");
    assert_eq!(row.get::<_, String>("package_id"), "pkg_lifetime");

    let unknown_page = post_json(
        &router,
        "/api/checkout",
        json!({"project": "scanner", "slug": "nope", "package": "$rc_lifetime"}),
    )
    .await;
    assert_eq!(unknown_page.status, StatusCode::NOT_FOUND);
    assert_eq!(
        unknown_page.body,
        json!({"message": "This page no longer exists."})
    );
    let expired_start = post_json(
        &router,
        "/api/checkout",
        json!({"project": "scanner", "slug": "old-sale", "package": "$rc_lifetime"}),
    )
    .await;
    assert_eq!(expired_start.status, StatusCode::GONE);
    assert_eq!(
        expired_start.body,
        json!({"message": "This link has expired."})
    );
    let no_plan = post_json(
        &router,
        "/api/checkout",
        json!({"project": "scanner", "slug": "spring-sale"}),
    )
    .await;
    assert_eq!(no_plan.status, StatusCode::BAD_REQUEST);
    assert_eq!(no_plan.body, json!({"message": "Pick a plan."}));

    // A discount code: the seeded one applies, an unknown one does not, no code is a 400.
    let applied = post_json(
        &router,
        "/api/discount",
        json!({"project": "scanner", "slug": "spring-sale", "package": "$rc_monthly", "code": "SPRING"}),
    )
    .await;
    assert_eq!(applied.status, StatusCode::OK, "{}", applied.text);
    assert_eq!(applied.body["valid"], json!(true), "{}", applied.text);
    assert!(
        applied.body["message"]
            .as_str()
            .is_some_and(|message| message.ends_with("applied at checkout.")),
        "{}",
        applied.text
    );
    let refused = post_json(
        &router,
        "/api/discount",
        json!({"project": "scanner", "slug": "spring-sale", "package": "$rc_monthly", "code": "NOPE"}),
    )
    .await;
    assert_eq!(refused.status, StatusCode::OK);
    assert_eq!(
        refused.body,
        json!({"valid": false, "message": "This code is not valid."})
    );
    let no_code = post_json(
        &router,
        "/api/discount",
        json!({"project": "scanner", "slug": "spring-sale", "package": "$rc_monthly", "code": " "}),
    )
    .await;
    assert_eq!(no_code.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        no_code.body,
        json!({"valid": false, "message": "Enter a code."})
    );

    // Funnel events: a viewed step is stored, everything else is a 204 with no body.
    let viewed = post_json(
        &router,
        "/api/events",
        json!({"type": "funnel_viewed", "funnel_id": "fnl_quiz", "session_id": "abcdefgh1234"}),
    )
    .await;
    assert_eq!(viewed.status, StatusCode::NO_CONTENT);
    assert_eq!(viewed.text, "");
    let stored: i64 = db
        .query_one(
            "select count(*) from funnel_events where funnel_id = 'fnl_quiz'",
            &[],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(stored, 1);
    for body in [
        json!({"type": "nope", "funnel_id": "fnl_quiz", "session_id": "abcdefgh1234"}),
        json!({"type": "funnel_viewed", "funnel_id": "nope", "session_id": "abcdefgh1234"}),
        json!({"type": "funnel_viewed", "funnel_id": "fnl_quiz", "session_id": "short"}),
    ] {
        let ignored = post_json(&router, "/api/events", body.clone()).await;
        assert_eq!(ignored.status, StatusCode::NO_CONTENT, "{body}");
        assert_eq!(ignored.text, "", "{body}");
    }

    // The SDK's hosted-checkout return pages.
    let cancel = get(&router, "/scanner/_/cancel").await;
    assert_eq!(cancel.status, StatusCode::OK);
    assert!(
        cancel.text.contains("Checkout cancelled"),
        "{}",
        cancel.text
    );
    let unknown_checkout = get(&router, "/scanner/_/success?co=wco_nope&session_id=cs_nope").await;
    assert_eq!(unknown_checkout.status, StatusCode::NOT_FOUND);
    assert!(
        unknown_checkout
            .text
            .contains("We could not find this checkout."),
        "{}",
        unknown_checkout.text
    );
    let no_ids = get(&router, "/scanner/_/success").await;
    assert_eq!(no_ids.status, StatusCode::NOT_FOUND);
    assert!(
        no_ids.text.contains("This page does not exist."),
        "{}",
        no_ids.text
    );
    // The success page of a purchase link without a checkout.
    let success = get(
        &router,
        "/scanner/spring-sale/success?co=wco_nope&session_id=cs_nope",
    )
    .await;
    assert_eq!(success.status, StatusCode::NOT_FOUND);
    assert!(
        success.text.contains("We could not find this checkout."),
        "{}",
        success.text
    );
    let success_no_ids = get(&router, "/scanner/spring-sale/success").await;
    assert_eq!(success_no_ids.status, StatusCode::NOT_FOUND);
}

/// Stripe answers the subscription and its customer (`emailFor`'s last resort).
struct StripeWithCustomer;

impl StripeGateway for StripeWithCustomer {
    fn send<'a>(&'a self, request: StripeRequest) -> StripeFuture<'a> {
        Box::pin(async move {
            let path = request
                .url
                .strip_prefix("https://api.stripe.com")
                .unwrap_or(&request.url)
                .split('?')
                .next()
                .unwrap_or("")
                .to_owned();
            match path.as_str() {
                "/v1/subscriptions/sub_open" => Ok(StripeResponse::json(
                    200,
                    json!({ "id": "sub_open", "customer": "cus_stripe_1" }).to_string(),
                )),
                "/v1/customers/cus_stripe_1" => Ok(StripeResponse::json(
                    200,
                    json!({ "id": "cus_stripe_1", "email": " payer@example.com " }).to_string(),
                )),
                _ => Ok(StripeResponse::json(404, "{}")),
            }
        })
    }
}

/// `payment-recovery.test.ts`: "the Stripe customer's email is used when $email is missing", for
/// the tick's sender; a failed Stripe read answers no address (the case is skipped `no_email`).
#[tokio::test]
async fn stripe_customer_email_reads_the_stripe_customer() {
    let database = TestDb::start(PAY_SEED).await;
    let url = database.url();
    let client = connect_ready(&url).await;
    client
        .batch_execute(SEED)
        .await
        .expect("seed the lifecycle fixture");

    let gateway: Arc<dyn StripeGateway> = Arc::new(StripeWithCustomer);
    let state = AppState::with_clock(&url, ts(NOW)).with_stripe_gateway(gateway);
    let email =
        super::stripe_customer_email(&state, &client, "proj_life", "app_life_stripe", "sub_open")
            .await;
    assert_eq!(email.as_deref(), Some("payer@example.com"));

    let missing = super::stripe_customer_email(
        &state,
        &client,
        "proj_life",
        "app_life_stripe",
        "sub_unknown",
    )
    .await;
    assert_eq!(missing, None);

    let offline = AppState::with_clock(&url, ts(NOW)).with_stripe_gateway(Arc::new(FakeStripe));
    let none = super::stripe_customer_email(
        &offline,
        &client,
        "proj_life",
        "app_life_stripe",
        "sub_open",
    )
    .await;
    assert_eq!(none, None);
}
