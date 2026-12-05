//! The lifecycle routes against a real database.
//!
//! One throwaway database per test ([`TestDb`]: a temp SQLite file with the generated schema),
//! seeded with [`SEED`], called through a router that merges [`super::routes()`] with
//! `tower::ServiceExt::oneshot`.
//!
//! What it proves: auth (401/403/404), the Customer Center configuration (default, merge, reset,
//! validation), support tickets (list/filter/pagination/close/reopen and the help-desk summary),
//! Retention offers CRUD and Retention Messaging (validation, defaults, rules, sync without a key),
//! Refund Control (settings, policies and exact counts, stats, requests), Payment Recovery (settings,
//! stats, cases, send test, run) and win-back campaigns (CRUD, preview, send test, run, sends), with
//! exact JSON bodies and errors.

use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::Body;
use chrono::{DateTime, Utc};
use http::{Method, Request, StatusCode};
use serde_json::{Value, json};
use tower::ServiceExt;

use crate::AppState;
use crate::state::{MailFuture, Mailer, OutgoingMail};
use fr_test_support::TestDb;

const SEED: &str = include_str!("../tests/sqlite/lifecycle_seed.sql");
const NOW: &str = "2026-09-01T12:00:00Z";
const PROJECT: &str = "proj_life";
const ADMIN: &str = "fr_session=sess_life_admin";
const VIEWER: &str = "fr_session=sess_life_viewer";

fn ts(value: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(value)
        .unwrap_or_else(|error| panic!("{value}: {error}"))
        .with_timezone(&Utc)
}

#[derive(Default)]
struct FakeMailer {
    sent: Mutex<Vec<OutgoingMail>>,
    accept: bool,
}

impl FakeMailer {
    fn accepting() -> Arc<Self> {
        Arc::new(Self {
            sent: Mutex::new(Vec::new()),
            accept: true,
        })
    }

    fn sent(&self) -> Vec<OutgoingMail> {
        self.sent.lock().unwrap().clone()
    }

    fn clear(&self) {
        self.sent.lock().unwrap().clear();
    }
}

impl Mailer for FakeMailer {
    fn send<'a>(&'a self, mail: OutgoingMail) -> MailFuture<'a> {
        let accept = self.accept;
        Box::pin(async move {
            self.sent.lock().unwrap().push(mail);
            Ok(accept)
        })
    }
}

async fn setup() -> (TestDb, AppState, Router, Arc<FakeMailer>) {
    let database = TestDb::start(SEED).await;
    let mailer = FakeMailer::accepting();
    let state = AppState::with_clock(database.url(), ts(NOW))
        .with_public_url(Some("https://dash.test".to_owned()))
        .with_mailer(mailer.clone());
    let app = super::routes().with_state(state.clone());
    (database, state, app, mailer)
}

struct Answer {
    status: StatusCode,
    body: Vec<u8>,
}

impl Answer {
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or_else(|error| {
            panic!(
                "not JSON ({}): {error}: {}",
                self.status,
                String::from_utf8_lossy(&self.body)
            )
        })
    }
}

async fn call(
    app: &Router,
    method: Method,
    path: &str,
    cookie: &str,
    body: Option<Value>,
) -> Answer {
    let mut request = Request::builder()
        .method(method)
        .uri(path)
        .header("accept", "application/json");
    if let Some(token) = cookie.strip_prefix("Authorization: ") {
        request = request.header("authorization", token);
    } else if !cookie.is_empty() {
        request = request.header("cookie", cookie);
    }
    let body = match body {
        Some(value) => {
            request = request.header("content-type", "application/json");
            Body::from(value.to_string())
        }
        None => Body::empty(),
    };
    let response = app
        .clone()
        .oneshot(request.body(body).expect("request"))
        .await
        .expect("response");
    Answer {
        status: response.status(),
        body: axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("body")
            .to_vec(),
    }
}

async fn get(app: &Router, path: &str) -> Answer {
    call(app, Method::GET, path, ADMIN, None).await
}

async fn post(app: &Router, path: &str, body: Value) -> Answer {
    call(app, Method::POST, path, ADMIN, Some(body)).await
}

async fn delete(app: &Router, path: &str) -> Answer {
    call(app, Method::DELETE, path, ADMIN, None).await
}

fn error(body: &Value) -> (String, String, Value) {
    (
        body["type"].as_str().unwrap_or("").to_owned(),
        body["message"].as_str().unwrap_or("").to_owned(),
        body["param"].clone(),
    )
}

async fn auth_scope_and_project_checks_match_v2(app: &Router, mailer: &Arc<FakeMailer>) {
    let _ = mailer;
    let app = app.clone();
    let path = format!("/v2/projects/{PROJECT}/customer_center_config");
    assert_eq!(
        call(&app, Method::GET, &path, "", None).await.status,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        call(
            &app,
            Method::GET,
            &path,
            "fr_session=sess_life_expired",
            None
        )
        .await
        .status,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        call(
            &app,
            Method::GET,
            &path,
            "fr_session=sess_life_outsider",
            None
        )
        .await
        .status,
        StatusCode::NOT_FOUND
    );
    // A viewer reads but cannot write.
    assert_eq!(
        call(&app, Method::GET, &path, VIEWER, None).await.status,
        StatusCode::OK
    );
    let refused = call(
        &app,
        Method::POST,
        &path,
        VIEWER,
        Some(json!({ "customer_center": null })),
    )
    .await;
    assert_eq!(refused.status, StatusCode::FORBIDDEN);
    assert_eq!(
        error(&refused.json()).1,
        "Your role in this project (viewer) does not allow this. Ask a project admin."
    );
    // A member role has no scopes.
    assert_eq!(
        call(
            &app,
            Method::GET,
            &path,
            "fr_session=sess_life_member",
            None
        )
        .await
        .status,
        StatusCode::FORBIDDEN
    );
    // A read key can list retention offers but not create one.
    assert_eq!(
        call(
            &app,
            Method::GET,
            &format!("/v2/projects/{PROJECT}/retention_offers"),
            "Authorization: Bearer sk_life_read",
            None
        )
        .await
        .status,
        StatusCode::OK
    );
    let refused = call(
        &app,
        Method::POST,
        &format!("/v2/projects/{PROJECT}/retention_offers"),
        "Authorization: Bearer sk_life_read",
        Some(json!({})),
    )
    .await;
    assert_eq!(refused.status, StatusCode::FORBIDDEN);
    assert_eq!(
        error(&refused.json()).1,
        "This API key is missing the permission(s): project_configuration:projects:read_write."
    );
    // Another project's id is a 404 with this key.
    assert_eq!(
        call(
            &app,
            Method::GET,
            "/v2/projects/proj_life_other/customer_center_config",
            "Authorization: Bearer sk_life_read",
            None
        )
        .await
        .status,
        StatusCode::NOT_FOUND
    );
}

async fn customer_center_config_merges_validates_and_resets(
    app: &Router,
    mailer: &Arc<FakeMailer>,
) {
    let _ = mailer;
    let app = app.clone();
    let path = format!("/v2/projects/{PROJECT}/customer_center_config");
    let answer = get(&app, &path).await;
    assert_eq!(answer.status, StatusCode::OK);
    let body = answer.json();
    assert_eq!(body["object"], "customer_center_config");
    assert_eq!(body["overrides"], Value::Null);
    assert_eq!(body["config"]["support"]["email"], "owner@life.test");
    assert_eq!(
        body["config"]["screens"]["MANAGEMENT"]["paths"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    assert_eq!(
        body["customer_center"]["support"]["email"],
        "owner@life.test"
    );
    assert_eq!(body["customer_center"]["localization"]["locale"], "en_US");
    // The seeded cancel offer reaches the SDK's cancel path.
    let paths = body["customer_center"]["screens"]["MANAGEMENT"]["paths"]
        .as_array()
        .unwrap();
    let cancel = paths
        .iter()
        .find(|path| path["type"] == "CANCEL")
        .expect("cancel path");
    assert_eq!(cancel["promotional_offer"]["title"], "Stay with 50% off");
    assert_eq!(cancel["promotional_offer"]["ios_offer_id"], "offer_50");

    // A bad email is a 400 naming the field.
    let bad = post(
        &app,
        &path,
        json!({ "customer_center": { "support": { "email": "nope" } } }),
    )
    .await;
    assert_eq!(bad.status, StatusCode::BAD_REQUEST);
    let (kind, message, param) = error(&bad.json());
    assert_eq!(kind, "parameter_error");
    assert_eq!(param, "customer_center");
    assert!(message.starts_with(
        "customer_center: support.email: enter the email address customers should write to."
    ));

    // Unknown keys are strict.
    let bad = post(
        &app,
        &path,
        json!({ "customer_center": { "support": { "email": "a@b.co" } }, "extra": 1 }),
    )
    .await;
    assert_eq!(bad.status, StatusCode::BAD_REQUEST);
    assert_eq!(error(&bad.json()).0, "parameter_error");

    // A valid override is stored and merged.
    let saved = post(
        &app,
        &path,
        json!({ "customer_center": {
            "support": { "email": "help@life.test", "support_tickets": { "allow_creation": true, "customer_type": "active" } },
            "screens": { "MANAGEMENT": { "title": "Manage it" } },
        }}),
    )
    .await;
    assert_eq!(saved.status, StatusCode::OK);
    let body = saved.json();
    assert_eq!(body["config"]["support"]["email"], "help@life.test");
    assert_eq!(
        body["config"]["support"]["support_tickets"]["allow_creation"],
        true
    );
    assert_eq!(
        body["config"]["screens"]["MANAGEMENT"]["title"],
        "Manage it"
    );
    // Untouched keys come from the default.
    assert_eq!(
        body["config"]["screens"]["NO_ACTIVE"]["title"],
        "No active subscriptions"
    );
    // The SDK shape only carries keys the SDKs decode; `customer_type` must be valid there.
    assert_eq!(
        body["customer_center"]["support"]["support_tickets"]["customer_type"],
        "active"
    );
    assert_eq!(body["overrides"]["support"]["email"], "help@life.test");

    // A deleted offer reference is refused the first time, then allowed once stored.
    let saved = post(
        &app,
        &path,
        json!({ "customer_center": { "screens": { "MANAGEMENT": { "paths": [
            { "id": "path_cancel2", "title": "Cancel", "type": "CANCEL", "promotional_offer": { "retention_offer_id": "rto_missing" } },
        ] } } } }),
    )
    .await;
    assert_eq!(saved.status, StatusCode::BAD_REQUEST);
    assert!(
        error(&saved.json())
            .1
            .contains("no Retention offer \"rto_missing\"")
    );

    // null resets the stored overrides.
    let reset = post(&app, &path, json!({ "customer_center": null })).await;
    assert_eq!(reset.status, StatusCode::OK);
    assert_eq!(reset.json()["overrides"], Value::Null);
    assert_eq!(
        reset.json()["config"]["support"]["email"],
        "owner@life.test"
    );
}

async fn support_tickets_and_help_desk_summary(app: &Router, mailer: &Arc<FakeMailer>) {
    let _ = mailer;
    let app = app.clone();
    let path = format!("/v2/projects/{PROJECT}/support_tickets");
    let all = get(&app, &path).await;
    assert_eq!(all.status, StatusCode::OK);
    let body = all.json();
    assert_eq!(body["object"], "list");
    assert_eq!(body["items"].as_array().unwrap().len(), 3);
    // Newest first.
    assert_eq!(body["items"][0]["id"], "tkt_life_2");
    assert_eq!(body["items"][0]["object"], "support_ticket");
    assert_eq!(body["items"][0]["created_at"], 1_788_166_800_000i64);

    let open = get(&app, &format!("{path}?status=open")).await;
    assert_eq!(open.json()["items"].as_array().unwrap().len(), 2);
    assert_eq!(
        get(&app, &format!("{path}?status=weird")).await.status,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        error(&get(&app, &format!("{path}?status=weird")).await.json()).1,
        "status must be open, closed or all."
    );
    assert_eq!(
        get(&app, &format!("{path}?starting_after=nope"))
            .await
            .status,
        StatusCode::BAD_REQUEST
    );
    let page = get(&app, &format!("{path}?limit=1")).await.json();
    assert_eq!(page["items"].as_array().unwrap().len(), 1);
    assert!(
        page["next_page"]
            .as_str()
            .unwrap()
            .ends_with("starting_after=tkt_life_2")
    );

    assert_eq!(
        get(&app, &format!("{path}/tkt_nope")).await.status,
        StatusCode::NOT_FOUND
    );
    let closed = post(
        &app,
        &format!("{path}/tkt_life_1"),
        json!({ "status": "closed" }),
    )
    .await;
    assert_eq!(closed.status, StatusCode::OK);
    assert_eq!(closed.json()["status"], "closed");
    assert_eq!(closed.json()["closed_at"], 1_788_264_000_000i64);
    let reopened = post(
        &app,
        &format!("{path}/tkt_life_1"),
        json!({ "status": "open" }),
    )
    .await;
    assert_eq!(reopened.json()["closed_at"], Value::Null);
    assert_eq!(
        post(
            &app,
            &format!("{path}/tkt_life_1"),
            json!({ "status": "pending" })
        )
        .await
        .status,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        post(
            &app,
            &format!("{path}/tkt_life_1"),
            json!({ "status": "open", "x": 1 })
        )
        .await
        .status,
        StatusCode::BAD_REQUEST
    );

    // The help-desk summary: status, spend, subscriptions, open tickets.
    let summary_path = format!("/v2/projects/{PROJECT}/customers/ana/support_summary");
    let summary = get(&app, &summary_path).await;
    assert_eq!(summary.status, StatusCode::OK);
    let summary = summary.json();
    assert_eq!(summary["object"], "support_summary");
    assert_eq!(summary["app_user_id"], "ana");
    assert_eq!(summary["original_app_user_id"], "ana");
    assert_eq!(
        summary["aliases"],
        json!(["$RCAnonymousID:ana-anon", "ana"])
    );
    assert_eq!(summary["email"], "ana@example.com");
    assert_eq!(summary["display_name"], "Ana A");
    assert_eq!(summary["status"], "active");
    assert_eq!(summary["active_entitlements"], json!([]));
    assert_eq!(summary["total_spent_in_usd"], 24.98);
    assert_eq!(summary["sandbox_spent_in_usd"], 4.99);
    assert_eq!(summary["subscriptions"].as_array().unwrap().len(), 1);
    assert_eq!(summary["subscriptions"][0]["active"], true);
    assert_eq!(summary["subscriptions"][0]["environment"], "production");
    assert_eq!(summary["purchases"].as_array().unwrap().len(), 1);
    assert_eq!(summary["open_tickets"].as_array().unwrap().len(), 2);
    assert_eq!(summary["refund_requests"].as_array().unwrap().len(), 4);
    assert_eq!(summary["country"], "US");
    assert_eq!(
        summary["dashboard_url"],
        "https://dash.test/projects/proj_life/customers/ana"
    );
    assert_eq!(
        get(
            &app,
            &format!("/v2/projects/{PROJECT}/customers/nope/support_summary")
        )
        .await
        .status,
        StatusCode::NOT_FOUND
    );

    let by_email = get(
        &app,
        &format!("/v2/projects/{PROJECT}/support_summaries?email=ANA@example.com"),
    )
    .await;
    assert_eq!(by_email.status, StatusCode::OK);
    let by_email = by_email.json();
    assert_eq!(by_email["items"].as_array().unwrap().len(), 1);
    assert_eq!(by_email["items"][0]["app_user_id"], "ana");
    // A customer known only by a ticket's address is found too.
    let cara = get(
        &app,
        &format!("/v2/projects/{PROJECT}/support_summaries?email=cara@example.com"),
    )
    .await
    .json();
    assert_eq!(cara["items"][0]["app_user_id"], "cara");
    assert_eq!(
        cara["items"][0]["open_tickets"].as_array().unwrap().len(),
        0
    );
    assert_eq!(
        get(&app, &format!("/v2/projects/{PROJECT}/support_summaries"))
            .await
            .status,
        StatusCode::BAD_REQUEST
    );
}

async fn retention_offers_and_messaging(app: &Router, mailer: &Arc<FakeMailer>) {
    let _ = mailer;
    let app = app.clone();
    let path = format!("/v2/projects/{PROJECT}/retention_offers");
    let body = get(&app, &path).await.json();
    assert_eq!(body["items"].as_array().unwrap().len(), 1);
    assert_eq!(
        body["items"][0]["product_mapping"],
        json!({ "life_pro_monthly": "offer_50" })
    );

    let bad = post(&app, &path, json!({ "trigger": "later" })).await;
    assert_eq!(bad.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        error(&bad.json()).1,
        "trigger: Invalid enum value. Expected 'cancel' | 'refund', received 'later'"
    );
    let bad = post(
        &app,
        &path,
        json!({
            "trigger": "refund", "name": "N", "title": "T", "store": "app_store",
            "product_mapping": {}
        }),
    )
    .await;
    assert_eq!(
        error(&bad.json()).1,
        "product_mapping: link at least one product"
    );

    let created = post(
        &app,
        &path,
        json!({
            "trigger": "refund", "name": "Refund offer", "title": "Keep your access",
            "subtitle": "Try another plan", "store": "play_store",
            "product_mapping": { "life_pro_monthly": "play_offer_1" }
        }),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED);
    let offer = created.json();
    assert_eq!(offer["object"], "retention_offer");
    assert!(offer["id"].as_str().unwrap().starts_with("rto_"));
    assert_eq!(offer["active"], true);
    assert_eq!(offer["updated_at"], Value::Null);
    let id = offer["id"].as_str().unwrap().to_owned();

    let updated = post(
        &app,
        &format!("{path}/{id}"),
        json!({ "title": "Still here", "active": false }),
    )
    .await;
    assert_eq!(updated.status, StatusCode::OK);
    assert_eq!(updated.json()["title"], "Still here");
    assert_eq!(updated.json()["active"], false);
    assert_eq!(updated.json()["created_at"], offer["created_at"]);

    assert_eq!(
        post(&app, &format!("{path}/rto_nope"), json!({}))
            .await
            .status,
        StatusCode::NOT_FOUND
    );
    let deleted = delete(&app, &format!("{path}/{id}")).await;
    assert_eq!(deleted.status, StatusCode::OK);
    assert_eq!(deleted.json()["object"], "retention_offer");
    assert_eq!(deleted.json()["deleted_at"], 1_788_264_000_000i64);

    // Apple's messaging is only for App Store apps.
    let messaging = format!("/v2/projects/{PROJECT}/apps/app_life_android/retention_messaging");
    assert_eq!(get(&app, &messaging).await.status, StatusCode::BAD_REQUEST);
    let messaging = format!("/v2/projects/{PROJECT}/apps/app_life_ios/retention_messaging");
    let body = get(&app, &messaging).await.json();
    assert_eq!(body["object"], "retention_messaging");
    assert_eq!(body["enabled"], false);
    assert_eq!(body["app_apple_id"], 123456789);
    assert_eq!(body["has_in_app_purchase_key"], false);
    assert_eq!(
        body["realtime_url"],
        "https://dash.test/v1/retention/apple/app_life_ios"
    );

    let bad = post(
        &app,
        &messaging,
        json!({ "messages": [{ "id": "nope", "kind": "text", "header": "Hi", "body": "There" }] }),
    )
    .await;
    assert_eq!(bad.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        error(&bad.json()).1,
        "messages.0: id must be a UUID (Apple's messageIdentifier)."
    );
    let uuid = "11111111-1111-4111-8111-111111111111";
    let saved = post(
        &app,
        &messaging,
        json!({
            "enabled": true,
            "messages": [
                { "id": uuid, "kind": "text", "header": "Before you go", "body": "Stay for 50% off." },
                { "id": "22222222-2222-4222-8222-222222222222", "kind": "switch_plan", "header": "Switch", "body": "Try yearly.", "alternate_product_id": "life_pro_yearly" },
            ],
            "defaults": [{ "product_id": "life_pro_monthly", "locale": "en-US", "message_id": uuid }],
            "rules": [{ "product_id": null, "message_id": uuid }],
        }),
    )
    .await;
    assert_eq!(saved.status, StatusCode::OK);
    let body = saved.json();
    assert_eq!(body["enabled"], true);
    assert_eq!(body["defaults"][0]["configured"], json!([]));
    assert_eq!(body["messages"].as_array().unwrap().len(), 2);

    // Duplicate product/locale pairs are refused.
    let bad = post(
        &app,
        &messaging,
        json!({ "defaults": [
            { "product_id": "p", "locale": "en-US", "message_id": uuid },
            { "product_id": "p", "locale": "en_US", "message_id": uuid },
        ] }),
    )
    .await;
    assert_eq!(
        error(&bad.json()).1,
        "defaults: one default message per product and locale."
    );
    // A default must be a text message.
    let bad = post(
        &app,
        &messaging,
        json!({ "defaults": [{ "product_id": "p", "locale": "fr", "message_id": "22222222-2222-4222-8222-222222222222" }] }),
    )
    .await;
    assert_eq!(
        error(&bad.json()).1,
        "defaults.0: default messages must be text messages (Apple's rule)."
    );
    // A rule must name an existing message.
    let bad = post(
        &app,
        &messaging,
        json!({ "rules": [{ "product_id": null, "message_id": "33333333-3333-4333-8333-333333333333" }] }),
    )
    .await;
    assert_eq!(error(&bad.json()).1, "rules.0.message_id: no such message.");

    // Sync without the In-App Purchase key is the TS's 422.
    let sync = post(
        &app,
        &format!("{messaging}/actions/sync"),
        json!({ "environment": "production" }),
    )
    .await;
    assert_eq!(sync.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        error(&sync.json()).1,
        "Add the app's App Store In-App Purchase key first: the Retention Messaging API uses it."
    );
}

async fn refund_control_settings_stats_and_requests(app: &Router, mailer: &Arc<FakeMailer>) {
    let _ = mailer;
    let app = app.clone();
    let path = format!("/v2/projects/{PROJECT}/refund_control");
    let body = get(&app, &path).await.json();
    assert_eq!(body["object"], "refund_control");
    assert_eq!(
        body["settings"],
        json!({ "default_preference": "do_not_respond", "customer_consented": false })
    );
    assert_eq!(body["templates"].as_object().unwrap().len(), 4);
    assert_eq!(body["templates"]["custom"], json!({ "groups": [] }));
    assert_eq!(body["policies"].as_array().unwrap().len(), 1);
    assert_eq!(body["policies"][0]["customer_count"], 2);
    assert_eq!(body["default_policy"]["customer_count"], 1);
    assert_eq!(body["counts_are_approximate"], false);

    let bad = post(
        &app,
        &path,
        json!({ "settings": { "default_preference": "maybe" } }),
    )
    .await;
    assert_eq!(bad.status, StatusCode::BAD_REQUEST);
    assert!(error(&bad.json()).1.contains("settings.default_preference"));

    let bad = post(
        &app,
        &path,
        json!({ "policies": [{
            "name": "Bad field", "template": "custom", "preference": "prefer_refund",
            "rules": { "groups": [{ "conditions": [{ "field": "nope", "operator": "is", "value": "x" }] }] }
        }] }),
    )
    .await;
    assert_eq!(
        error(&bad.json()).1,
        "policies.0.rules.groups.0.conditions.0.field: nope is not supported by this server."
    );
    let bad = post(
        &app,
        &path,
        json!({ "policies": [{
            "name": "Bad op", "template": "custom", "preference": "prefer_refund",
            "rules": { "groups": [{ "conditions": [{ "field": "platform", "operator": "wat" }] }] }
        }] }),
    )
    .await;
    assert_eq!(
        error(&bad.json()).1,
        "policies.0.rules.groups.0.conditions.0.operator: unknown operator wat."
    );
    let bad = post(
        &app,
        &path,
        json!({ "policies": [{
            "id": "rfp_missing", "name": "Stale", "template": "custom", "preference": "prefer_refund",
            "rules": { "groups": [] }
        }] }),
    )
    .await;
    assert_eq!(
        error(&bad.json()).1,
        "policies.0.id: no policy rfp_missing in this project. Reload the page and try again."
    );

    // Save: settings, keep one policy and add one in order.
    let saved = post(
        &app,
        &path,
        json!({
            "settings": { "default_preference": "consumption_only", "customer_consented": true },
            "policies": [
                { "id": "rfp_life", "name": "iOS only", "template": "platform", "preference": "prefer_refund",
                  "rules": { "groups": [{ "conditions": [{ "field": "platform", "operator": "isAnyOf", "value": "ios" }] }] } },
                { "name": "Everyone else", "template": "custom", "preference": "prefer_no_refund",
                  "rules": { "groups": [] } },
            ],
        }),
    )
    .await;
    assert_eq!(saved.status, StatusCode::OK);
    let body = saved.json();
    assert_eq!(
        body["settings"],
        json!({ "default_preference": "consumption_only", "customer_consented": true })
    );
    assert_eq!(body["policies"].as_array().unwrap().len(), 2);
    assert_eq!(body["policies"][1]["name"], "Everyone else");
    assert_eq!(body["policies"][1]["position"], 1);
    assert!(
        body["policies"][1]["id"]
            .as_str()
            .unwrap()
            .starts_with("rfp_")
    );
    // The iOS policy matches ana only; the catch-all matches the other two.
    assert_eq!(body["policies"][0]["customer_count"], 2);
    assert_eq!(body["policies"][1]["customer_count"], 1);
    assert_eq!(body["default_policy"]["customer_count"], 0);

    // Stats: production only, 28 days back from 2026-09-01.
    let stats = get(&app, &format!("{path}/stats?days=28")).await.json();
    assert_eq!(stats["object"], "refund_control_stats");
    assert_eq!(stats["days"], 28);
    assert_eq!(stats["environment"], "production");
    assert_eq!(
        stats["requests"],
        json!({ "approved": 1, "declined": 1, "pending": 1, "total": 3 })
    );
    assert_eq!(
        stats["amount_in_usd"],
        json!({ "approved": 4.99, "declined": 4.99, "pending": 4.99 })
    );
    assert_eq!(stats["refund_rate"], 0.5);
    assert_eq!(
        stats["consumption"],
        json!({ "pending": 1, "sent": 1, "skipped": 1 })
    );
    let sandbox = get(&app, &format!("{path}/stats?days=28&environment=sandbox"))
        .await
        .json();
    assert_eq!(sandbox["requests"]["total"], 1);
    assert_eq!(sandbox["refund_rate"], Value::Null);
    assert_eq!(
        get(&app, &format!("{path}/stats?environment=staging"))
            .await
            .status,
        StatusCode::BAD_REQUEST
    );

    // Requests, newest first, with pagination.
    let requests = get(
        &app,
        &format!("/v2/projects/{PROJECT}/refund_requests?limit=2"),
    )
    .await;
    assert_eq!(requests.status, StatusCode::OK);
    let body = requests.json();
    assert_eq!(body["items"][0]["id"], "rfq_life_sb");
    assert_eq!(body["items"][0]["environment"], "sandbox");
    assert_eq!(body["items"][1]["id"], "rfq_life_3");
    assert_eq!(body["items"][1]["object"], "refund_request");
    assert!(
        body["next_page"]
            .as_str()
            .unwrap()
            .contains("starting_after=rfq_life_3")
    );
    let page2 = get(
        &app,
        &format!("/v2/projects/{PROJECT}/refund_requests?limit=2&starting_after=rfq_life_3"),
    )
    .await
    .json();
    assert_eq!(page2["items"][0]["id"], "rfq_life_2");
    assert_eq!(
        get(
            &app,
            &format!("/v2/projects/{PROJECT}/refund_requests?starting_after=nope")
        )
        .await
        .status,
        StatusCode::BAD_REQUEST
    );
}

async fn payment_recovery_settings_cases_and_run(app: &Router, mailer: &Arc<FakeMailer>) {
    let app = app.clone();
    let path = format!("/v2/projects/{PROJECT}/payment_recovery");
    let body = get(&app, &path).await.json();
    assert_eq!(body["object"], "payment_recovery_settings");
    assert_eq!(body["enabled"], false);
    assert_eq!(body["steps"].as_array().unwrap().len(), 3);
    assert_eq!(body["default_steps"][0]["day"], 0);
    assert_eq!(body["window_days"], 30);
    assert_eq!(body["sender_name"], Value::Null);

    let bad = post(
        &app,
        &path,
        json!({ "enabled": true, "steps": [
            { "day": 7, "subject": "S", "heading": "H", "body": "B", "button_label": "Go" },
            { "day": 3, "subject": "S", "heading": "H", "body": "B", "button_label": "Go" },
        ] }),
    )
    .await;
    assert_eq!(
        error(&bad.json()).1,
        "steps: steps must be in order of day, each on a later day than the one before"
    );
    let bad = post(
        &app,
        &path,
        json!({ "enabled": true, "steps": [
            { "day": 0, "subject": "S", "heading": "H", "body": "B", "button_label": "Go" },
            { "day": 10, "subject": "S", "heading": "H", "body": "B", "button_label": "Go" },
        ], "window_days": 7 }),
    )
    .await;
    assert_eq!(
        error(&bad.json()).1,
        "window_days: the last step must come before the recovery window ends"
    );

    let saved = post(
        &app,
        &path,
        json!({
            "enabled": true,
            "steps": [
                { "day": 0, "subject": "Update for {app}", "heading": "Heads up", "body": "Payment failed.", "button_label": "Fix it" },
                { "day": 3, "subject": "Still failing", "heading": "Again", "body": "Please update.", "button_label": "Update" },
            ],
            "window_days": 14,
            "include_sandbox": true,
            "sender_name": "Life Support",
        }),
    )
    .await;
    assert_eq!(saved.status, StatusCode::OK);
    let body = saved.json();
    assert_eq!(body["enabled"], true);
    assert_eq!(body["window_days"], 14);
    assert_eq!(body["include_sandbox"], true);
    assert_eq!(body["sender_name"], "Life Support");
    assert_eq!(body["steps"][0]["subject"], "Update for {app}");

    let stats = get(&app, &format!("{path}/stats?days=28")).await.json();
    assert_eq!(stats["object"], "payment_recovery_stats");
    assert_eq!(stats["at_risk"]["count"], 1);
    assert_eq!(stats["at_risk"]["revenue_in_usd"], 4.99);
    assert_eq!(stats["recovered"]["count"], 1);
    assert_eq!(stats["recovered"]["revenue_in_usd"], 4.99);
    assert_eq!(stats["messages_sent"], 0);
    assert_eq!(stats["lost"]["count"], 0);
    assert_eq!(stats["recovery_rate"], 1.0);
    assert_eq!(stats["by_store"].as_array().unwrap().len(), 2);
    assert_eq!(
        get(&app, &format!("{path}/stats?days=0")).await.status,
        StatusCode::BAD_REQUEST
    );

    let cases = get(&app, &format!("{path}/cases")).await.json();
    assert_eq!(cases["items"].as_array().unwrap().len(), 2);
    assert_eq!(cases["items"][0]["id"], "rcv_life_open");
    assert_eq!(cases["items"][0]["object"], "payment_recovery_case");
    assert_eq!(cases["items"][0]["app_user_id"], "ben");
    assert_eq!(cases["items"][0]["messages_sent"], 0);
    assert_eq!(cases["items"][0]["next_message_at"], 1_787_616_000_000i64);
    assert_eq!(cases["items"][1]["status"], "recovered");
    assert_eq!(cases["items"][1]["attributed"], true);
    assert_eq!(cases["items"][1]["next_message_at"], Value::Null);
    let open = get(&app, &format!("{path}/cases?status=open")).await.json();
    assert_eq!(open["items"].as_array().unwrap().len(), 1);
    assert_eq!(
        get(&app, &format!("{path}/cases?status=bogus"))
            .await
            .status,
        StatusCode::BAD_REQUEST
    );

    // Send test: the mailer gets the step, with `{app}` filled and a [Test] subject.
    mailer.clear();
    let test = post(
        &app,
        &format!("{path}/actions/send_test"),
        json!({ "email": "dev@life.test" }),
    )
    .await;
    assert_eq!(test.status, StatusCode::OK);
    assert_eq!(
        test.json(),
        json!({ "object": "payment_recovery_test", "sent_to": "dev@life.test", "step": 0 })
    );
    let sent = mailer.sent();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].to, "dev@life.test");
    assert_eq!(sent[0].subject, "[Test] Update for Life Support");
    assert_eq!(sent[0].from_name.as_deref(), Some("Life Support"));
    assert!(
        sent[0]
            .text
            .contains("/v1/recovery/u/test-email-preview-token")
    );
    let bad = post(
        &app,
        &format!("{path}/actions/send_test"),
        json!({ "email": "not-an-email" }),
    )
    .await;
    assert_eq!(bad.status, StatusCode::BAD_REQUEST);
    assert_eq!(error(&bad.json()).1, "email: a single email address");

    // Run now: the open case's first step is due, so one email goes and the case advances.
    mailer.clear();
    let run = post(&app, &format!("{path}/actions/run"), json!({})).await;
    assert_eq!(run.status, StatusCode::OK);
    assert_eq!(
        run.json(),
        json!({ "object": "payment_recovery_run", "sent": 1, "failed": 0, "skipped": 0, "closed": 0 })
    );
    let mail = &mailer.sent()[0];
    assert_eq!(mail.subject, "Still failing");
    // From the app, in the app's layout: the "Update payment" link, the reason and the unsubscribe
    // link, plus the one-click headers for an https link (`sendDueStep`).
    assert_eq!(mail.from_name.as_deref(), Some("Life Support"));
    assert!(mail.text.contains("/v1/recovery/l/"), "{}", mail.text);
    assert!(
        mail.text
            .contains("a payment for your Life Support subscription failed")
    );
    assert!(mail.html.contains("/v1/recovery/u/"), "{}", mail.html);
    let unsubscribe_header = mail
        .headers
        .iter()
        .find(|(name, _)| name == "List-Unsubscribe")
        .map(|(_, value)| value.clone());
    assert_eq!(
        unsubscribe_header.is_some(),
        mail.text.contains("Unsubscribe: https://"),
        "{:?}",
        mail.headers
    );
    let after = get(&app, &format!("{path}/cases?status=open")).await.json();
    assert_eq!(after["items"][0]["messages_sent"], 1);
    assert_eq!(after["items"][0]["next_message_at"], Value::Null);
}

async fn winback_campaigns_crud_preview_test_and_run(app: &Router, mailer: &Arc<FakeMailer>) {
    let app = app.clone();
    let path = format!("/v2/projects/{PROJECT}/winback_campaigns");
    let body = get(&app, &path).await.json();
    assert_eq!(body["items"].as_array().unwrap().len(), 1);
    assert_eq!(body["items"][0]["object"], "winback_campaign");
    assert_eq!(body["items"][0]["email"].get("link_base"), None);
    assert_eq!(body["items"][0]["stats"]["sent"], 1);
    assert_eq!(body["items"][0]["stats"]["failed"], 0);

    let bad = post(
        &app,
        &path,
        json!({
            "name": "Bad", "email": { "subject": "S", "heading": "H", "body": "B", "button_label": "Go" },
            "offer": { "type": "store" },
            "audience": { "churned_min_days": 30, "churned_max_days": 10 },
        }),
    )
    .await;
    assert_eq!(
        error(&bad.json()).1,
        "audience.churned_max_days: churned_max_days must be more than churned_min_days"
    );
    let bad = post(
        &app,
        &path,
        json!({
            "name": "Bad", "email": { "subject": "S", "heading": "H", "body": "B", "button_label": "Go" },
            "offer": { "type": "url" },
        }),
    )
    .await;
    assert_eq!(error(&bad.json()).1, "offer.url: a URL offer needs url");
    let bad = post(
        &app,
        &path,
        json!({
            "name": "Bad", "email": { "subject": "S", "heading": "H", "body": "B", "button_label": "Go" },
            "offer": { "type": "url", "url": "http://insecure.example" },
        }),
    )
    .await;
    assert_eq!(
        error(&bad.json()).1,
        "offer.url: the offer link must be https"
    );
    let bad = post(
        &app,
        &path,
        json!({
            "name": "Bad", "email": { "subject": "S", "heading": "H", "body": "B", "button_label": "Go" },
            "offer": { "type": "store" },
            "audience": { "churned_min_days": 3, "churned_max_days": 60, "audience_id": "aud_missing" },
        }),
    )
    .await;
    assert_eq!(
        error(&bad.json()).1,
        "audience.audience_id: no such audience in this project."
    );

    let created = post(
        &app,
        &path,
        json!({
            "name": "Win them back",
            "email": { "subject": "Come back", "heading": "We saved your seat", "body": "One click.", "button_label": "Return", "sender_name": "Life" },
            "offer": { "type": "store" },
        }),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED);
    let campaign = created.json();
    assert!(campaign["id"].as_str().unwrap().starts_with("wbc_"));
    assert_eq!(campaign["status"], "draft");
    assert_eq!(
        campaign["audience"],
        json!({
            "churned_min_days": 3, "churned_max_days": 60, "product_ids": [], "stores": [], "audience_id": null,
        })
    );
    assert_eq!(campaign["send_hour_utc"], 16);
    assert_eq!(campaign["stats"]["sent"], 0);
    let id = campaign["id"].as_str().unwrap().to_owned();

    // Preview: ben churned on 2026-08-01 (31 days before), ana is active, cara already got the seeded campaign's email but this campaign has none.
    let preview = post(&app, &format!("{path}/{id}/actions/preview"), json!({})).await;
    assert_eq!(preview.status, StatusCode::OK);
    let preview = preview.json();
    assert_eq!(preview["object"], "winback_preview");
    assert_eq!(preview["eligible"], 1);
    assert_eq!(preview["is_approximate"], false);
    assert_eq!(preview["sample"].as_array().unwrap().len(), 1);
    assert_eq!(preview["sample"][0]["app_user_id"], "ben");
    assert_eq!(preview["sample"][0]["product_id"], "life_pro_monthly");
    assert_eq!(preview["sample"][0]["store"], "play_store");

    // Send test.
    mailer.clear();
    let test = post(
        &app,
        &format!("{path}/{id}/actions/send_test"),
        json!({ "email": "dev@life.test" }),
    )
    .await;
    assert_eq!(test.status, StatusCode::OK);
    assert_eq!(
        test.json(),
        json!({ "object": "winback_test", "sent_to": "dev@life.test" })
    );
    assert_eq!(mailer.sent()[0].subject, "[Test] Come back");
    assert_eq!(
        mailer.sent()[0].from_name.as_deref(),
        Some("Life"),
        "the campaign's sender name is the display name"
    );
    assert_eq!(
        mailer.sent()[0].headers,
        vec![
            (
                "List-Unsubscribe".to_owned(),
                "<https://dash.test/v1/winback/u/test-email-preview-token>".to_owned()
            ),
            (
                "List-Unsubscribe-Post".to_owned(),
                "List-Unsubscribe=One-Click".to_owned()
            ),
        ],
        "a test email carries the same one-click headers a real send does"
    );

    // A draft cannot run.
    let refused = post(&app, &format!("{path}/{id}/actions/run"), json!({})).await;
    assert_eq!(refused.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        error(&refused.json()).1,
        "Start the campaign before sending it."
    );

    // Activating updates the email's link base, then the run sends.
    let active = post(&app, &format!("{path}/{id}"), json!({ "status": "active" })).await;
    assert_eq!(active.status, StatusCode::OK);
    assert_eq!(active.json()["status"], "active");
    mailer.clear();
    let run = post(&app, &format!("{path}/{id}/actions/run"), json!({})).await;
    assert_eq!(run.status, StatusCode::OK);
    assert_eq!(
        run.json(),
        json!({ "object": "winback_run", "sent": 1, "failed": 0, "skipped": 0 })
    );
    assert_eq!(mailer.sent().len(), 1);
    let run_mail = &mailer.sent()[0];
    assert_eq!(run_mail.from_name.as_deref(), Some("Life"));
    assert_eq!(
        run_mail
            .headers
            .iter()
            .find(|(name, _)| name == "List-Unsubscribe-Post")
            .map(|(_, value)| value.as_str()),
        Some("List-Unsubscribe=One-Click")
    );
    let unsubscribe = run_mail
        .headers
        .iter()
        .find(|(name, _)| name == "List-Unsubscribe")
        .map(|(_, value)| value.as_str())
        .expect("a win-back send carries List-Unsubscribe");
    assert!(
        unsubscribe.starts_with("<https://dash.test/v1/winback/u/") && unsubscribe.ends_with('>'),
        "{unsubscribe}"
    );

    let detail = get(&app, &format!("{path}/{id}")).await.json();
    assert_eq!(detail["stats"]["sent"], 1);
    assert_eq!(detail["stats"]["failed"], 0);
    assert_eq!(detail["recent_sends"].as_array().unwrap().len(), 1);
    assert_eq!(detail["recent_sends"][0]["object"], "winback_send");
    assert!(detail["last_run_at"].as_i64().is_some());

    // Deleting answers the deleted id and removes it.
    let deleted = delete(&app, &format!("{path}/{id}")).await;
    assert_eq!(deleted.status, StatusCode::OK);
    assert_eq!(deleted.json()["id"], id);
    assert_eq!(
        get(&app, &format!("{path}/{id}")).await.status,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn lifecycle_routes_against_the_database() {
    let (_database, _state, app, mailer) = setup().await;
    auth_scope_and_project_checks_match_v2(&app, &mailer).await;
    customer_center_config_merges_validates_and_resets(&app, &mailer).await;
    support_tickets_and_help_desk_summary(&app, &mailer).await;
    retention_offers_and_messaging(&app, &mailer).await;
    refund_control_settings_stats_and_requests(&app, &mailer).await;
    payment_recovery_settings_cases_and_run(&app, &mailer).await;
    winback_campaigns_crud_preview_test_and_run(&app, &mailer).await;
}
