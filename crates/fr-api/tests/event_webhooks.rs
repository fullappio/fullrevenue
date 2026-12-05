//! Recorded events queue customer webhook deliveries (`queueDeliveries`, `services/events.ts`),
//! against a real database.
//!
//! Mirrors `packages/contract/test/rest-webhooks.test.ts` ("delivers the event with Authorization
//! and a valid HMAC signature", "filters by environment and event type", the paused webhook) and
//! the SUBSCRIBER_ALIAS opt-in rule of `webhook-payloads.test.ts`:
//! - an INITIAL_PURCHASE through `POST /v1/receipts` (Test Store, so sandbox) queues exactly one
//!   pending delivery per matching webhook, due now: no filter, `sandbox`, the app's own filter
//!   and a filter naming INITIAL_PURCHASE match; `production`, another app, a RENEWAL-only filter,
//!   an opt-in-only filter (SUBSCRIBER_ALIAS) and a paused webhook get nothing;
//! - the queued event is the stored `{api_version, event}` payload, and the delivery tick sends it
//!   with the webhook's Authorization header and a valid `X-RevenueCat-Webhook-Signature`;
//! - a restore from another app user id records TRANSFER, which is queued too;
//! - re-posting the receipt records no event and queues nothing more.

use axum::Router;
use axum::body::Body;
use chrono::{DateTime, Utc};
use http::{Method, Request, StatusCode};
use serde_json::{Value, json};
use std::sync::Mutex;
use tower::ServiceExt;

use fr_api::AppState;
use fr_api::webhook_delivery::{
    HttpFuture, HttpRequest, HttpResponse, HttpTransport, deliver_due, verify_signature,
};
use fr_db::Executor;
use fr_test_support::{TestDb as TestDatabase, connect_ready};

const SEED: &str = r#"
insert into projects (id, name) values ('proj_events', 'Events');
insert into apps (id, project_id, name, type, public_key) values
  ('app_test', 'proj_events', 'Test', 'test_store', 'test_events_key'),
  ('app_ios', 'proj_events', 'iOS', 'app_store', 'appl_events_key');
insert into products (id, project_id, app_id, store_identifier, type, duration, test_store_price_micros, test_store_price_currency) values
  ('prod_monthly', 'proj_events', 'app_test', 'pro_monthly', 'subscription', 'P1M', 9990000, 'USD');
insert into entitlements (id, project_id, lookup_key, display_name) values ('ent_pro', 'proj_events', 'pro', 'Pro');
insert into entitlement_products (entitlement_id, product_id) values ('ent_pro', 'prod_monthly');
insert into webhooks (id, project_id, name, url, authorization_header, signing_secret, environment, app_id, event_types, enabled, created_at) values
  ('wh_all', 'proj_events', 'All', 'https://hooks.test/all', 'Bearer abc', 'whsec_all', 'both', null, null, true, '2026-01-01T00:00:00Z'),
  ('wh_sandbox', 'proj_events', 'Sandbox', 'https://hooks.test/sandbox', null, 'whsec_sandbox', 'sandbox', null, null, true, '2026-01-01T00:00:01Z'),
  ('wh_app', 'proj_events', 'Test app', 'https://hooks.test/app', null, 'whsec_app', 'both', 'app_test', '["INITIAL_PURCHASE","TRANSFER"]', true, '2026-01-01T00:00:02Z'),
  ('wh_production', 'proj_events', 'Production', 'https://hooks.test/production', null, 'whsec_production', 'production', null, null, true, '2026-01-01T00:00:03Z'),
  ('wh_other_app', 'proj_events', 'iOS only', 'https://hooks.test/ios', null, 'whsec_ios', 'both', 'app_ios', null, true, '2026-01-01T00:00:04Z'),
  ('wh_renewal', 'proj_events', 'Renewals', 'https://hooks.test/renewal', null, 'whsec_renewal', 'both', null, '["RENEWAL"]', true, '2026-01-01T00:00:05Z'),
  ('wh_alias', 'proj_events', 'Aliases', 'https://hooks.test/alias', null, 'whsec_alias', 'both', null, '["SUBSCRIBER_ALIAS"]', true, '2026-01-01T00:00:06Z'),
  ('wh_paused', 'proj_events', 'Paused', 'https://hooks.test/paused', null, 'whsec_paused', 'both', null, null, false, '2026-01-01T00:00:07Z');
"#;

fn ts(value: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(value)
        .expect("timestamp")
        .with_timezone(&Utc)
}

async fn post(router: &Router, body: &Value) -> (StatusCode, Value) {
    let response = router
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/v1/receipts")
                .header("authorization", "Bearer test_events_key")
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .expect("request"),
        )
        .await
        .expect("response");
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
        .await
        .expect("body");
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

/// `(webhook_id, event type, status, next_attempt_at)` of every queued delivery, in webhook order.
async fn deliveries(client: &fr_db::Client) -> Vec<(String, String, String, DateTime<Utc>)> {
    client
        .query(
            "select d.webhook_id, e.type, d.status, d.next_attempt_at from webhook_deliveries d \
             join events e on e.id = d.event_id order by e.created_at, d.webhook_id",
            &[],
        )
        .await
        .expect("deliveries")
        .iter()
        .map(|row| {
            (
                row.get("webhook_id"),
                row.get("type"),
                row.get("status"),
                row.get("next_attempt_at"),
            )
        })
        .collect()
}

struct Recorder(Mutex<Vec<HttpRequest>>);

impl HttpTransport for Recorder {
    fn send<'a>(&'a self, request: HttpRequest) -> HttpFuture<'a> {
        Box::pin(async move {
            self.0.lock().expect("lock").push(request);
            Ok(HttpResponse {
                status: 200,
                body: "ok".to_owned(),
                ms: 3,
            })
        })
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn recorded_events_queue_matching_webhook_deliveries() {
    let database = TestDatabase::start(SEED).await;
    let url = database.url();
    let now = ts("2026-11-30T12:00:00.500Z");
    let router = fr_api::router_with_state(AppState::with_clock(&url, now));
    let client = connect_ready(&url).await;

    // 1. INITIAL_PURCHASE: one delivery per matching webhook, pending and due now.
    let receipt = json!({
        "app_user_id": "buyer",
        "fetch_token": "test_1764504000000_8f9b2f0e-3c3a-4d7e-9d0a-1f2e3d4c5b6a",
        "product_id": "pro_monthly",
        "price": 9.99,
        "currency": "USD",
    });
    let (status, _) = post(&router, &receipt).await;
    assert_eq!(status, StatusCode::OK);
    let queued = deliveries(&client).await;
    assert_eq!(
        queued
            .iter()
            .map(|(hook, kind, status, at)| (hook.as_str(), kind.as_str(), status.as_str(), *at))
            .collect::<Vec<_>>(),
        vec![
            ("wh_all", "INITIAL_PURCHASE", "pending", now),
            ("wh_app", "INITIAL_PURCHASE", "pending", now),
            ("wh_sandbox", "INITIAL_PURCHASE", "pending", now),
        ]
    );
    // Delivery ids are lower-case v4 UUIDs (`crypto.randomUUID()`).
    let ids: Vec<String> = client
        .query("select id from webhook_deliveries", &[])
        .await
        .expect("ids")
        .iter()
        .map(|row| row.get("id"))
        .collect();
    for id in &ids {
        assert_eq!(id.len(), 36, "{id}");
        assert_eq!(&id[14..15], "4", "{id}");
        assert!(matches!(&id[19..20], "8" | "9" | "a" | "b"), "{id}");
        assert_eq!(id, &id.to_lowercase());
    }

    // 2. Re-posting the receipt derives nothing and queues nothing.
    let (status, _) = post(&router, &receipt).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(deliveries(&client).await.len(), 3);

    // 3. The delivery tick sends the stored payload, signed, with the webhook's Authorization.
    let payload: Value = client
        .query_one(
            "select payload from events where type = 'INITIAL_PURCHASE'",
            &[],
        )
        .await
        .expect("event")
        .get("payload");
    let recorder = Recorder(Mutex::new(Vec::new()));
    let sent = deliver_due(&client, &recorder, now).await.expect("tick");
    assert_eq!(sent, 3);
    let requests = recorder.0.lock().expect("lock").clone();
    let to_all = requests
        .iter()
        .find(|request| request.url == "https://hooks.test/all")
        .expect("sent to wh_all");
    let header = |name: &str| {
        to_all
            .headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.clone())
    };
    assert_eq!(header("authorization").as_deref(), Some("Bearer abc"));
    let signature = header("x-revenuecat-webhook-signature").expect("signature");
    assert!(verify_signature(
        "whsec_all",
        &to_all.body,
        &signature,
        300,
        now
    ));
    let body: Value = serde_json::from_str(&to_all.body).expect("JSON body");
    assert_eq!(body, payload);
    assert_eq!(body["api_version"], json!("1.0"));
    assert_eq!(body["event"]["type"], json!("INITIAL_PURCHASE"));
    assert_eq!(body["event"]["app_user_id"], json!("buyer"));
    assert_eq!(body["event"]["environment"], json!("SANDBOX"));
    assert_eq!(body["event"]["price"], json!(9.99));
    let delivered: i64 = client
        .query_one(
            "select count(*) from webhook_deliveries where status = 'delivered'",
            &[],
        )
        .await
        .expect("count")
        .get(0);
    assert_eq!(delivered, 3);

    // 4. A restore from another app user id moves the chain: TRANSFER is queued to the webhooks
    //    that take it (wh_app names it; the unfiltered ones take every event).
    let restore = json!({
        "app_user_id": "second_device",
        "fetch_token": receipt["fetch_token"],
        "product_id": "pro_monthly",
        "is_restore": true,
    });
    let (status, _) = post(&router, &restore).await;
    assert_eq!(status, StatusCode::OK);
    let transfers: Vec<String> = deliveries(&client)
        .await
        .into_iter()
        .filter(|(_, kind, _, _)| kind == "TRANSFER")
        .map(|(hook, _, _, _)| hook)
        .collect();
    assert_eq!(transfers, ["wh_all", "wh_app", "wh_sandbox"]);
}
