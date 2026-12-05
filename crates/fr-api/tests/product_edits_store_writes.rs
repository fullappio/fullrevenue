//! The product editor's commit, its store writes included, against a real database:
//! `POST …/product_edits/{id}/actions/commit` and `…/actions/retry`.
//!
//! It starts the fixture, seeds [`SEED`], injects fake App Store Connect and Google Play gateways
//! that record every request, and calls the axum router with `tower::ServiceExt::oneshot`.
//!
//! What it proves:
//! - an App Store in-app purchase is created with the TypeScript's body
//!   (`POST /v2/inAppPurchases`), then its price schedule is written whole with the base territory
//!   (`POST /v1/inAppPurchasePriceSchedules`), the row succeeds with the store id kept on the edit
//!   and the product added to the catalog;
//! - an App Store subscription price change reads the current schedule and the price points, then
//!   schedules the exact price (`POST /v1/subscriptionPrices`, `preserveCurrentPrice`);
//! - a Google Play subscription is created with its base plan
//!   (`monetization.subscriptions.create`), activated, recorded and added to the catalog;
//! - an existing Play base plan is patched with the new regional price
//!   (`monetization.subscriptions.patch`, `updateMask=basePlans`);
//! - a store refusal (429, 401) becomes the row's error, the summary counts say so, and the retry
//!   endpoint sends the failed rows again and succeeds; a Play 409 is the row's error too;
//! - the commit's per-app lock is released and the edit status is `committed` / `failed`.

use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::Body;
use chrono::{DateTime, Utc};
use http::{Method, Request, StatusCode};
use serde_json::{Value, json};
use tower::ServiceExt;

use fr_api::{
    AppState, AppleFuture, AppleGateway, PlayFuture, PlayGateway, PlayTokenFuture, PlayTokenSource,
};
use fr_stores::apple::AppleRequest;
use fr_stores::google::api::{PlayRequest, PlayResponse, ServiceAccount};

use fr_db::Executor;
use fr_test_support::{TestDb, connect_ready};

const NOW: &str = "2026-09-01T12:00:00Z";

fn ts(value: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(value)
        .unwrap_or_else(|error| panic!("{value}: {error}"))
        .with_timezone(&Utc)
}

const HOST: &str = "api.example.test";
const ADMIN: Option<&str> = Some("fr_session=sess_admin");

const SEED: &str = r#"
insert into projects (id, name) values ('proj_writes', 'Store writes');
insert into users (id, email) values ('usr_admin', 'admin@example.com');
insert into memberships (user_id, project_id, role) values ('usr_admin', 'proj_writes', 'admin');
insert into sessions (id, user_id, expires_at) values ('sess_admin', 'usr_admin', '2027-09-30T00:00:00.000Z');

insert into apps (id, project_id, name, type, bundle_id, public_key, credentials, secret_hints, created_at) values
  ('app_iap', 'proj_writes', 'IAP', 'app_store', 'com.example.iap', 'appl_iap000000000000',
   '{"app_store_connect_api_key_id":"CONN1","app_store_connect_api_key_issuer":"CISS1"}',
   '{"app_store_connect_api_key":"set"}', '2026-01-01T00:00:00.000Z'),
  ('app_subs', 'proj_writes', 'Subs', 'app_store', 'com.example.subs', 'appl_subs00000000000',
   '{"app_store_connect_api_key_id":"CONN1","app_store_connect_api_key_issuer":"CISS1"}',
   '{"app_store_connect_api_key":"set"}', '2026-01-01T00:00:01.000Z'),
  ('app_refuse', 'proj_writes', 'Refuse', 'app_store', 'com.example.refuse', 'appl_refuse000000000',
   '{"app_store_connect_api_key_id":"CONN1","app_store_connect_api_key_issuer":"CISS1"}',
   '{"app_store_connect_api_key":"set"}', '2026-01-01T00:00:02.000Z'),
  ('app_play_new', 'proj_writes', 'Play new', 'play_store', 'com.example.playnew', 'goog_playnew00000000',
   '{}', '{"play_service_account_credentials_json":"svc@example.iam.gserviceaccount.com"}',
   '2026-01-01T00:00:03.000Z'),
  ('app_play_patch', 'proj_writes', 'Play patch', 'play_store', 'com.example.playpatch', 'goog_playpatch000000',
   '{}', '{"play_service_account_credentials_json":"svc@example.iam.gserviceaccount.com"}',
   '2026-01-01T00:00:04.000Z'),
  ('app_play_conflict', 'proj_writes', 'Play conflict', 'play_store', 'com.example.playconflict', 'goog_playconflict0',
   '{}', '{"play_service_account_credentials_json":"svc@example.iam.gserviceaccount.com"}',
   '2026-01-01T00:00:05.000Z');

insert into products (id, project_id, app_id, store_identifier, type, display_name, duration, state, created_at) values
  ('prod_subs', 'proj_writes', 'app_subs', 'pro_monthly', 'subscription', 'Pro Monthly', 'P1M', 'active', '2026-01-02T00:00:00.000Z'),
  ('prod_play_patch', 'proj_writes', 'app_play_patch', 'play_monthly:monthly-base', 'subscription', 'Play Monthly', 'P1M', 'active', '2026-01-02T00:00:01.000Z');

insert into store_listings (app_id, project_id, store_identifier, type, display_name, duration, store_state, group_id, group_name, store_ref, base_territory, base_currency, base_price_micros, prices, editable, note, refreshed_at) values
  ('app_subs', 'proj_writes', 'pro_monthly', 'subscription', 'Pro Monthly', 'P1M', 'APPROVED', 'grp_1', 'Pro', 'asc_sub_1', 'USA', 'USD', 9990000,
   '[{"territory":"USA","currency":"USD","amount_micros":9990000}]', true, null, '2026-01-03T00:00:00.000Z'),
  ('app_refuse', 'proj_writes', 'pro_monthly', 'subscription', 'Pro Monthly', 'P1M', 'APPROVED', 'grp_1', 'Pro', 'asc_sub_1', 'USA', 'USD', 9990000,
   '[{"territory":"USA","currency":"USD","amount_micros":9990000}]', true, null, '2026-01-03T00:00:01.000Z'),
  ('app_play_patch', 'proj_writes', 'play_monthly:monthly-base', 'subscription', 'Play Monthly', 'P1M', 'ACTIVE', null, null, 'play_monthly', 'FR', 'EUR', 8990000,
   '[{"territory":"FR","currency":"EUR","amount_micros":8990000}]', true, null, '2026-01-03T00:00:02.000Z');

insert into product_edits (id, project_id, app_id, store, status, file_name, csv, errors, warnings, summary, options, created, created_by, locked_until, committed_at, created_at, updated_at) values
  ('pedit_iap', 'proj_writes', 'app_iap', 'app_store', 'ready', 'iap.csv', 'csv', '[]', '[]', '{}',
   '{"preserve_current_price":true}', '{}', 'usr_admin', null, null, '2026-08-30T10:00:00.000Z', '2026-08-30T10:00:00.000Z'),
  ('pedit_subs', 'proj_writes', 'app_subs', 'app_store', 'ready', 'subs.csv', 'csv', '[]', '[]', '{}',
   '{"preserve_current_price":true}', '{}', 'usr_admin', null, null, '2026-08-30T10:01:00.000Z', '2026-08-30T10:01:00.000Z'),
  ('pedit_play_new', 'proj_writes', 'app_play_new', 'play_store', 'ready', 'new.csv', 'csv', '[]', '[]', '{}',
   '{}', '{}', 'usr_admin', null, null, '2026-08-30T10:02:00.000Z', '2026-08-30T10:02:00.000Z'),
  ('pedit_play_patch', 'proj_writes', 'app_play_patch', 'play_store', 'ready', 'patch.csv', 'csv', '[]', '[]', '{}',
   '{}', '{}', 'usr_admin', null, null, '2026-08-30T10:03:00.000Z', '2026-08-30T10:03:00.000Z'),
  ('pedit_refuse_429', 'proj_writes', 'app_refuse', 'app_store', 'ready', '429.csv', 'csv', '[]', '[]', '{}',
   '{"preserve_current_price":true}', '{}', 'usr_admin', null, null, '2026-08-30T10:04:00.000Z', '2026-08-30T10:04:00.000Z'),
  ('pedit_refuse_401', 'proj_writes', 'app_refuse', 'app_store', 'ready', '401.csv', 'csv', '[]', '[]', '{}',
   '{"preserve_current_price":true}', '{}', 'usr_admin', null, null, '2026-08-30T10:05:00.000Z', '2026-08-30T10:05:00.000Z'),
  ('pedit_play_conflict', 'proj_writes', 'app_play_conflict', 'play_store', 'ready', 'conflict.csv', 'csv', '[]', '[]', '{}',
   '{}', '{}', 'usr_admin', null, null, '2026-08-30T10:06:00.000Z', '2026-08-30T10:06:00.000Z');

insert into product_edit_rows (edit_id, idx, kind, line, store_identifier, territory, currency, old_micros, new_micros, product, status, error, attempts, updated_at) values
  ('pedit_iap', 0, 'new_product', 2, 'lifetime_plus', 'USA', 'USD', null, 4990000,
   '{"type":"non_consumable","duration":null,"display_name":"Lifetime Plus","group":null}', 'pending', null, 0, '2026-08-30T10:00:00.000Z'),
  ('pedit_iap', 1, 'new_product', 3, 'lifetime_plus', 'GBR', 'GBP', null, 5990000,
   '{"type":"non_consumable","duration":null,"display_name":"Lifetime Plus","group":null}', 'pending', null, 0, '2026-08-30T10:00:00.000Z'),
  ('pedit_subs', 0, 'price_change', 2, 'pro_monthly', 'USA', 'USD', 9990000, 10990000, null, 'pending', null, 0, '2026-08-30T10:01:00.000Z'),
  ('pedit_play_new', 0, 'new_product', 2, 'play_annual:annual-base', 'US', 'USD', null, 79990000,
   '{"type":"subscription","duration":"P1Y","display_name":"Play Annual","group":null}', 'pending', null, 0, '2026-08-30T10:02:00.000Z'),
  ('pedit_play_patch', 0, 'price_change', 2, 'play_monthly:monthly-base', 'FR', 'EUR', 8990000, 9990000, null, 'pending', null, 0, '2026-08-30T10:03:00.000Z'),
  ('pedit_refuse_429', 0, 'price_change', 2, 'pro_monthly', 'USA', 'USD', 9990000, 10990000, null, 'pending', null, 0, '2026-08-30T10:04:00.000Z'),
  ('pedit_refuse_401', 0, 'price_change', 2, 'pro_monthly', 'GBR', 'GBP', 8990000, 9990000, null, 'pending', null, 0, '2026-08-30T10:05:00.000Z'),
  ('pedit_play_conflict', 0, 'new_product', 2, 'play_conflict:base', 'US', 'USD', null, 4990000,
   '{"type":"subscription","duration":"P1M","display_name":"Conflict","group":null}', 'pending', null, 0, '2026-08-30T10:06:00.000Z');
"#;

async fn send(
    router: &Router,
    method: Method,
    path: &str,
    cookie: Option<&str>,
    body: Option<&Value>,
) -> (StatusCode, Value) {
    let mut request = Request::builder()
        .method(method)
        .uri(path)
        .header(http::header::HOST, HOST);
    if let Some(cookie) = cookie {
        request = request.header(http::header::COOKIE, cookie);
    }
    let payload = match body {
        Some(body) => {
            request = request.header(http::header::CONTENT_TYPE, "application/json");
            Body::from(serde_json::to_vec(body).expect("body serializes"))
        }
        None => Body::empty(),
    };
    let response = router
        .clone()
        .oneshot(request.body(payload).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 4 * 1024 * 1024)
        .await
        .unwrap();
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).expect("JSON body")
    };
    (status, body)
}

async fn post(router: &Router, path: &str, body: Value) -> (StatusCode, Value) {
    send(router, Method::POST, path, ADMIN, Some(&body)).await
}

async fn get(router: &Router, path: &str) -> (StatusCode, Value) {
    send(router, Method::GET, path, ADMIN, None).await
}

/// `plain:` sealed values (the form a server without an encryption key writes), like the other
/// store suites.
async fn seed_keys(client: &fr_db::Client) {
    use base64::Engine as _;
    use p256::pkcs8::EncodePrivateKey;
    let secret = p256::SecretKey::random(&mut rand::rngs::OsRng);
    let pem = secret
        .to_pkcs8_pem(p256::pkcs8::LineEnding::LF)
        .expect("pkcs8")
        .to_string();
    let plain = |value: Value| {
        format!(
            "plain:{}",
            base64::engine::general_purpose::STANDARD.encode(value.to_string())
        )
    };
    let apple = plain(json!({ "app_store_connect_api_key": pem }));
    for app in ["app_iap", "app_subs", "app_refuse"] {
        client
            .execute(
                "update apps set secrets = $2 where id = $1",
                &[&app, &apple],
            )
            .await
            .expect("save the App Store Connect key");
    }
    let play = plain(json!({
        "play_service_account_credentials_json": json!({
            "client_email": "svc@example.iam.gserviceaccount.com",
            "private_key": "-----BEGIN PRIVATE KEY-----\nfake\n-----END PRIVATE KEY-----\n"
        })
        .to_string()
    }));
    for app in ["app_play_new", "app_play_patch", "app_play_conflict"] {
        client
            .execute("update apps set secrets = $2 where id = $1", &[&app, &play])
            .await
            .expect("save the Play key");
    }
}

// ---- Fake App Store Connect ----------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
struct RecordedApple {
    method: String,
    url: String,
    body: Option<Value>,
}

type AppleAnswer = Box<dyn Fn(&AppleRequest) -> (u16, Value) + Send + Sync>;

struct AppleFake {
    answer: AppleAnswer,
    requests: Arc<Mutex<Vec<RecordedApple>>>,
}

impl AppleFake {
    fn new(answer: impl Fn(&AppleRequest) -> (u16, Value) + Send + Sync + 'static) -> Self {
        Self {
            answer: Box::new(answer),
            requests: Arc::new(Mutex::new(Vec::new())),
        }
    }

    fn recorded(&self) -> Vec<RecordedApple> {
        self.requests.lock().unwrap().clone()
    }
}

impl AppleGateway for AppleFake {
    fn send<'a>(&'a self, request: AppleRequest) -> AppleFuture<'a> {
        self.requests.lock().unwrap().push(RecordedApple {
            method: request.method.as_str().to_owned(),
            url: request.url.clone(),
            body: request
                .body
                .as_deref()
                .map(|body| serde_json::from_str(body).expect("a JSON body")),
        });
        let (status, body) = (self.answer)(&request);
        Box::pin(async move {
            Ok(fr_stores::apple::AppleResponse {
                status,
                body: body.to_string(),
                retry_after: None,
            })
        })
    }
}

fn apple_path(request: &AppleRequest) -> &str {
    request
        .url
        .strip_prefix("https://api.appstoreconnect.apple.com")
        .unwrap_or(&request.url)
}

fn iap_create_answer(request: &AppleRequest) -> (u16, Value) {
    let prefix = apple_path(request);
    if prefix.starts_with("/v1/apps?") {
        return (
            200,
            json!({"data": [{"id": "asc_app_iap", "type": "apps", "attributes": {"bundleId": "com.example.iap"}}]}),
        );
    }
    if request.method == fr_stores::apple::AppleMethod::Post {
        if prefix == "/v2/inAppPurchases" {
            return (
                201,
                json!({"data": {"id": "asc_iap_new", "type": "inAppPurchases"}}),
            );
        }
        if prefix == "/v1/inAppPurchasePriceSchedules" {
            return (
                201,
                json!({"data": {"id": "sched_new", "type": "inAppPurchasePriceSchedules"}}),
            );
        }
    }
    if prefix.starts_with("/v2/inAppPurchases/asc_iap_new/iapPriceSchedule") {
        return (
            404,
            json!({"errors": [{"title": "Not Found", "code": "NOT_FOUND"}]}),
        );
    }
    if prefix.starts_with("/v2/inAppPurchases/asc_iap_new/pricePoints?") {
        return (
            200,
            json!({"data": [
                {"id": "pp_499_usa", "type": "inAppPurchasePricePoints", "attributes": {"customerPrice": "4.99"},
                 "relationships": {"territory": {"data": {"type": "territories", "id": "USA"}}}},
                {"id": "pp_599_gbr", "type": "inAppPurchasePricePoints", "attributes": {"customerPrice": "5.99"},
                 "relationships": {"territory": {"data": {"type": "territories", "id": "GBR"}}}}
            ]}),
        );
    }
    (503, json!({"errors": [{"title": "Unexpected"}]}))
}

fn subscription_price_answer(request: &AppleRequest) -> (u16, Value) {
    let prefix = apple_path(request);
    if request.method == fr_stores::apple::AppleMethod::Post && prefix == "/v1/subscriptionPrices" {
        return (
            201,
            json!({"data": {"id": "price_new", "type": "subscriptionPrices"}}),
        );
    }
    if prefix.starts_with("/v1/subscriptions/asc_sub_1/prices?") {
        return (
            200,
            json!({
                "data": [
                    {
                        "id": "sp_old", "type": "subscriptionPrices",
                        "attributes": {"startDate": null, "preserved": false},
                        "relationships": {
                            "subscriptionPricePoint": {"data": {"type": "subscriptionPricePoints", "id": "pp_old"}},
                            "territory": {"data": {"type": "territories", "id": "USA"}}
                        }
                    },
                    {
                        "id": "sp_old_gbp", "type": "subscriptionPrices",
                        "attributes": {"startDate": null, "preserved": false},
                        "relationships": {
                            "subscriptionPricePoint": {"data": {"type": "subscriptionPricePoints", "id": "pp_old_gbp"}},
                            "territory": {"data": {"type": "territories", "id": "GBR"}}
                        }
                    }
                ],
                "included": [
                    {"id": "pp_old", "type": "subscriptionPricePoints", "attributes": {"customerPrice": "9.99"},
                     "relationships": {"territory": {"data": {"type": "territories", "id": "USA"}}}},
                    {"id": "pp_old_gbp", "type": "subscriptionPricePoints", "attributes": {"customerPrice": "8.99"},
                     "relationships": {"territory": {"data": {"type": "territories", "id": "GBR"}}}},
                    {"id": "USA", "type": "territories", "attributes": {"currency": "USD"}},
                    {"id": "GBR", "type": "territories", "attributes": {"currency": "GBP"}}
                ]
            }),
        );
    }
    if prefix.starts_with("/v1/subscriptions/asc_sub_1/pricePoints?") {
        let (point, price, territory) = if prefix.contains("GBR") {
            ("pp_new_gbp", "9.99", "GBR")
        } else {
            ("pp_new", "10.99", "USA")
        };
        return (
            200,
            json!({"data": [
                {"id": point, "type": "subscriptionPricePoints", "attributes": {"customerPrice": price},
                 "relationships": {"territory": {"data": {"type": "territories", "id": territory}}}}
            ]}),
        );
    }
    (503, json!({"errors": [{"title": "Unexpected"}]}))
}

fn refusing_apple(
    answer: fn(&AppleRequest) -> (u16, Value),
) -> impl Fn(&AppleRequest) -> (u16, Value) {
    move |request: &AppleRequest| answer(request)
}

fn too_many_requests(request: &AppleRequest) -> (u16, Value) {
    let _ = request;
    (
        429,
        json!({"errors": [{"title": "Too Many Requests", "detail": "Slow down", "code": "RATE_LIMIT"}]}),
    )
}

fn unauthorized(request: &AppleRequest) -> (u16, Value) {
    let _ = request;
    (
        401,
        json!({"errors": [{"title": "Unauthorized", "detail": "The key is invalid.", "code": "NOT_AUTHORIZED"}]}),
    )
}

// ---- Fake Google Play ----------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
struct RecordedPlay {
    method: String,
    url: String,
    body: Option<Value>,
}

type PlayAnswer = Box<dyn Fn(&PlayRequest) -> (u16, Value) + Send + Sync>;

struct PlayFake {
    answer: PlayAnswer,
    requests: Arc<Mutex<Vec<RecordedPlay>>>,
}

impl PlayFake {
    fn new(answer: impl Fn(&PlayRequest) -> (u16, Value) + Send + Sync + 'static) -> Self {
        Self {
            answer: Box::new(answer),
            requests: Arc::new(Mutex::new(Vec::new())),
        }
    }

    fn recorded(&self) -> Vec<RecordedPlay> {
        self.requests.lock().unwrap().clone()
    }
}

impl PlayGateway for PlayFake {
    fn send<'a>(&'a self, request: PlayRequest) -> PlayFuture<'a> {
        self.requests.lock().unwrap().push(RecordedPlay {
            method: request.method.as_str().to_owned(),
            url: request.url.clone(),
            body: request
                .body
                .as_deref()
                .map(|body| serde_json::from_str(body).expect("a JSON body")),
        });
        let (status, body) = (self.answer)(&request);
        Box::pin(async move { Ok(PlayResponse::json(status, body.to_string())) })
    }
}

struct PlayTokens;

impl PlayTokenSource for PlayTokens {
    fn access_token<'a>(&'a self, _account: &'a ServiceAccount) -> PlayTokenFuture<'a> {
        Box::pin(async { Ok("play-access-token".to_owned()) })
    }
}

fn play_path(request: &PlayRequest) -> &str {
    request
        .url
        .strip_prefix(
            "https://androidpublisher.googleapis.com/androidpublisher/v3/applications/com.example.",
        )
        .unwrap_or(&request.url)
}

fn play_create_answer(request: &PlayRequest) -> (u16, Value) {
    let prefix = play_path(request);
    if request.method == fr_stores::google::api::PlayMethod::Get
        && prefix == "playnew/subscriptions/play_annual"
    {
        return (
            404,
            json!({"error": {"message": "not found", "status": "NOT_FOUND"}}),
        );
    }
    if request.method == fr_stores::google::api::PlayMethod::Post && prefix == "playnew/edits" {
        return (200, json!({"id": "edit_1"}));
    }
    if request.method == fr_stores::google::api::PlayMethod::Get
        && prefix == "playnew/edits/edit_1/details"
    {
        return (200, json!({"defaultLanguage": "en-US"}));
    }
    if request.method == fr_stores::google::api::PlayMethod::Delete
        && prefix == "playnew/edits/edit_1"
    {
        return (204, json!({}));
    }
    if request.method == fr_stores::google::api::PlayMethod::Post
        && prefix.starts_with("playnew/subscriptions?")
    {
        return (200, json!({"productId": "play_annual"}));
    }
    if request.method == fr_stores::google::api::PlayMethod::Post
        && prefix == "playnew/subscriptions/play_annual/basePlans/annual-base:activate"
    {
        return (200, json!({"productId": "play_annual"}));
    }
    (503, json!({"error": {"message": "unexpected"}}))
}

fn play_patch_answer(request: &PlayRequest) -> (u16, Value) {
    let prefix = play_path(request);
    if request.method == fr_stores::google::api::PlayMethod::Get
        && prefix == "playpatch/subscriptions/play_monthly"
    {
        return (
            200,
            json!({
                "packageName": "com.example.playpatch",
                "productId": "play_monthly",
                "listings": [{"languageCode": "en-US", "title": "Play Monthly"}],
                "basePlans": [{
                    "basePlanId": "monthly-base",
                    "autoRenewingBasePlanType": {"billingPeriodDuration": "P1M"},
                    "regionalConfigs": [{
                        "regionCode": "FR", "newSubscriberAvailability": true,
                        "price": {"currencyCode": "EUR", "units": "8", "nanos": 990000000}
                    }]
                }]
            }),
        );
    }
    if request.method == fr_stores::google::api::PlayMethod::Patch
        && prefix.starts_with("playpatch/subscriptions/play_monthly?")
    {
        return (200, json!({"productId": "play_monthly"}));
    }
    (503, json!({"error": {"message": "unexpected"}}))
}

fn play_conflict_answer(request: &PlayRequest) -> (u16, Value) {
    let prefix = play_path(request);
    if request.method == fr_stores::google::api::PlayMethod::Get
        && prefix == "playconflict/subscriptions/play_conflict"
    {
        return (
            404,
            json!({"error": {"message": "not found", "status": "NOT_FOUND"}}),
        );
    }
    if request.method == fr_stores::google::api::PlayMethod::Post && prefix == "playconflict/edits"
    {
        return (200, json!({"id": "edit_1"}));
    }
    if request.method == fr_stores::google::api::PlayMethod::Get
        && prefix == "playconflict/edits/edit_1/details"
    {
        return (200, json!({"defaultLanguage": "en-US"}));
    }
    if request.method == fr_stores::google::api::PlayMethod::Delete
        && prefix == "playconflict/edits/edit_1"
    {
        return (204, json!({}));
    }
    if request.method == fr_stores::google::api::PlayMethod::Post
        && prefix.starts_with("playconflict/subscriptions?")
    {
        return (
            409,
            json!({"error": {"message": "Already exists.", "status": "ALREADY_EXISTS"}}),
        );
    }
    (503, json!({"error": {"message": "unexpected"}}))
}

fn apple_state(url: &str, fake: Arc<AppleFake>) -> AppState {
    AppState::with_clock(url, ts(NOW)).with_apple_gateway(fake)
}

fn play_state(url: &str, fake: Arc<PlayFake>) -> AppState {
    AppState::with_clock(url, ts(NOW))
        .with_play_gateway(fake)
        .with_play_tokens(Arc::new(PlayTokens))
}

fn body_of<'a>(requests: &'a [RecordedApple], method: &str, path: &str) -> &'a Value {
    let found = requests
        .iter()
        .find(|request| request.method == method && request.url.ends_with(path))
        .unwrap_or_else(|| panic!("no {method} {path} in {requests:#?}"));
    found.body.as_ref().expect("a body")
}

fn play_body_of<'a>(requests: &'a [RecordedPlay], method: &str, path: &str) -> &'a Value {
    let found = requests
        .iter()
        .find(|request| request.method == method && request.url.contains(path))
        .unwrap_or_else(|| panic!("no {method} {path} in {requests:#?}"));
    found.body.as_ref().expect("a body")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn product_editor_commit_writes_app_store_and_play_products() {
    let database = TestDb::start(SEED).await;
    let url = database.url();
    let client = connect_ready(&url).await;
    seed_keys(&client).await;
    drop(client);

    // ---- App Store: a new in-app purchase, its price schedule --------------------------------
    let apple = Arc::new(AppleFake::new(iap_create_answer));
    let router = fr_api::router_with_state(apple_state(&url, Arc::clone(&apple)));
    let (status, body) = post(
        &router,
        "/v2/projects/proj_writes/product_edits/pedit_iap/actions/commit",
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["status"], json!("committed"), "{body}");
    assert_eq!(
        body["results"],
        json!({"pending": 0, "succeeded": 2, "failed": 0}),
        "{body}"
    );
    assert_eq!(body["rows"][0]["status"], json!("succeeded"));
    assert_eq!(body["rows"][1]["status"], json!("succeeded"));

    let requests = apple.recorded();
    let spent = body_of(&requests, "POST", "/v2/inAppPurchases");
    assert_eq!(
        spent,
        &json!({"data": {
            "type": "inAppPurchases",
            "attributes": {
                "name": "Lifetime Plus",
                "productId": "lifetime_plus",
                "inAppPurchaseType": "NON_CONSUMABLE"
            },
            "relationships": {"app": {"data": {"type": "apps", "id": "asc_app_iap"}}}
        }}),
        "{requests:#?}"
    );
    let schedule = body_of(&requests, "POST", "/v1/inAppPurchasePriceSchedules");
    assert_eq!(
        schedule["data"]["relationships"]["baseTerritory"],
        json!({"data": {"type": "territories", "id": "USA"}}),
        "{schedule}"
    );
    let ids: Vec<&str> = schedule["included"]
        .as_array()
        .expect("included")
        .iter()
        .map(|item| {
            item["relationships"]["inAppPurchasePricePoint"]["data"]["id"]
                .as_str()
                .expect("point id")
        })
        .collect();
    assert_eq!(ids, vec!["pp_499_usa", "pp_599_gbr"], "{schedule}");
    assert_eq!(
        schedule["data"]["relationships"]["manualPrices"]["data"],
        json!([
            {"type": "inAppPurchasePrices", "id": "${price0}"},
            {"type": "inAppPurchasePrices", "id": "${price1}"}
        ]),
        "{schedule}"
    );

    // The store id is kept on the edit and the product joins the catalog.
    let client = connect_ready(&url).await;
    let created: Value = client
        .query_one(
            "select created from product_edits where id = 'pedit_iap'",
            &[],
        )
        .await
        .expect("the edit")
        .get("created");
    assert_eq!(created, json!({"lifetime_plus": "asc_iap_new"}));
    let product = client
        .query_opt(
            "select store_identifier, type, display_name, duration from products \
             where project_id = 'proj_writes' and store_identifier = 'lifetime_plus'",
            &[],
        )
        .await
        .expect("the catalog product");
    let product = product.expect("the new product is in the catalog");
    assert_eq!(product.get::<_, String>("type"), "non_consumable");
    assert_eq!(
        product.get::<_, Option<String>>("display_name").as_deref(),
        Some("Lifetime Plus")
    );
    drop(client);

    // ---- App Store: an existing subscription's price -----------------------------------------
    let apple = Arc::new(AppleFake::new(subscription_price_answer));
    let router = fr_api::router_with_state(apple_state(&url, Arc::clone(&apple)));
    let (status, body) = post(
        &router,
        "/v2/projects/proj_writes/product_edits/pedit_subs/actions/commit",
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["status"], json!("committed"), "{body}");
    assert_eq!(body["rows"][0]["status"], json!("succeeded"), "{body}");
    let requests = apple.recorded();
    let price = body_of(&requests, "POST", "/v1/subscriptionPrices");
    assert_eq!(
        price,
        &json!({"data": {
            "type": "subscriptionPrices",
            "attributes": {"preserveCurrentPrice": true},
            "relationships": {
                "subscription": {"data": {"type": "subscriptions", "id": "asc_sub_1"}},
                "subscriptionPricePoint": {"data": {"type": "subscriptionPricePoints", "id": "pp_new"}},
                "territory": {"data": {"type": "territories", "id": "USA"}}
            }
        }})
    );

    // ---- Play: a new subscription with its base plan ------------------------------------------
    let play = Arc::new(PlayFake::new(play_create_answer));
    let router = fr_api::router_with_state(play_state(&url, Arc::clone(&play)));
    let (status, body) = post(
        &router,
        "/v2/projects/proj_writes/product_edits/pedit_play_new/actions/commit",
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["status"], json!("committed"), "{body}");
    assert_eq!(body["rows"][0]["status"], json!("succeeded"), "{body}");
    let requests = play.recorded();
    let created = play_body_of(&requests, "POST", "/subscriptions?productId=play_annual");
    assert_eq!(
        created,
        &json!({
            "packageName": "com.example.playnew",
            "productId": "play_annual",
            "listings": [{"languageCode": "en-US", "title": "Play Annual"}],
            "basePlans": [{
                "basePlanId": "annual-base",
                "autoRenewingBasePlanType": {"billingPeriodDuration": "P1Y"},
                "regionalConfigs": [{
                    "regionCode": "US",
                    "newSubscriberAvailability": true,
                    "price": {"currencyCode": "USD", "units": "79", "nanos": 990000000}
                }]
            }]
        }),
        "{requests:#?}"
    );
    assert!(
        requests.iter().any(|request| request
            .url
            .ends_with("/subscriptions/play_annual/basePlans/annual-base:activate")),
        "{requests:#?}"
    );
    let client = connect_ready(&url).await;
    let created: Value = client
        .query_one(
            "select created from product_edits where id = 'pedit_play_new'",
            &[],
        )
        .await
        .expect("the edit")
        .get("created");
    assert_eq!(
        created,
        json!({"play_annual:annual-base": "play_annual:annual-base"})
    );
    drop(client);

    // ---- Play: an existing base plan's price --------------------------------------------------
    let play = Arc::new(PlayFake::new(play_patch_answer));
    let router = fr_api::router_with_state(play_state(&url, Arc::clone(&play)));
    let (status, body) = post(
        &router,
        "/v2/projects/proj_writes/product_edits/pedit_play_patch/actions/commit",
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["status"], json!("committed"), "{body}");
    assert_eq!(body["rows"][0]["status"], json!("succeeded"), "{body}");
    let requests = play.recorded();
    let patch = play_body_of(
        &requests,
        "PATCH",
        "/subscriptions/play_monthly?updateMask=basePlans",
    );
    assert_eq!(
        patch["basePlans"][0]["regionalConfigs"][0]["price"],
        json!({"currencyCode": "EUR", "units": "9", "nanos": 990000000}),
        "{patch}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn product_editor_commit_records_store_refusals_and_retries() {
    let database = TestDb::start(SEED).await;
    let url = database.url();
    let client = connect_ready(&url).await;
    seed_keys(&client).await;
    drop(client);

    // ---- 429: the row fails with the store's words; the retry sends it again ------------------
    let refusing = Arc::new(AppleFake::new(refusing_apple(too_many_requests)));
    let router = fr_api::router_with_state(apple_state(&url, Arc::clone(&refusing)));
    let (status, body) = post(
        &router,
        "/v2/projects/proj_writes/product_edits/pedit_refuse_429/actions/commit",
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["status"], json!("failed"), "{body}");
    assert_eq!(
        body["results"],
        json!({"pending": 0, "succeeded": 0, "failed": 1}),
        "{body}"
    );
    assert_eq!(
        body["rows"][0]["error"],
        json!(
            "App Store Connect is not responding (Too Many Requests: Slow down). Try again later."
        ),
        "{body}"
    );
    assert_eq!(body["rows"][0]["attempts"], json!(1));

    // The retry: the same rows, sent again (attempts 2), now written.
    let apple = Arc::new(AppleFake::new(subscription_price_answer));
    let router = fr_api::router_with_state(apple_state(&url, Arc::clone(&apple)));
    let (status, body) = post(
        &router,
        "/v2/projects/proj_writes/product_edits/pedit_refuse_429/actions/retry",
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["status"], json!("committed"), "{body}");
    assert_eq!(body["rows"][0]["status"], json!("succeeded"), "{body}");
    assert_eq!(body["rows"][0]["attempts"], json!(2), "{body}");

    // ---- 401: the key is refused, every row fails with the key message ------------------------
    let refusing = Arc::new(AppleFake::new(refusing_apple(unauthorized)));
    let router = fr_api::router_with_state(apple_state(&url, Arc::clone(&refusing)));
    let (status, body) = post(
        &router,
        "/v2/projects/proj_writes/product_edits/pedit_refuse_401/actions/commit",
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["status"], json!("failed"), "{body}");
    assert_eq!(
        body["rows"][0]["error"],
        json!(
            "App Store Connect refused the API key (401). Changing prices needs a team key with \
             the App Manager role."
        ),
        "{body}"
    );
    let apple = Arc::new(AppleFake::new(subscription_price_answer));
    let router = fr_api::router_with_state(apple_state(&url, Arc::clone(&apple)));
    let (status, body) = post(
        &router,
        "/v2/projects/proj_writes/product_edits/pedit_refuse_401/actions/retry",
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["status"], json!("committed"), "{body}");

    // ---- Play 409: the row carries Play's refusal ---------------------------------------------
    let play = Arc::new(PlayFake::new(play_conflict_answer));
    let router = fr_api::router_with_state(play_state(&url, Arc::clone(&play)));
    let (status, body) = post(
        &router,
        "/v2/projects/proj_writes/product_edits/pedit_play_conflict/actions/commit",
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["status"], json!("failed"), "{body}");
    assert_eq!(
        body["rows"][0]["error"],
        json!("Google Play: Already exists."),
        "{body}"
    );

    // The summary counts the rows the detail route shows.
    let (status, detail) = get(
        &router,
        "/v2/projects/proj_writes/product_edits/pedit_play_conflict",
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{detail}");
    assert_eq!(
        detail["results"],
        json!({"pending": 0, "succeeded": 0, "failed": 1}),
        "{detail}"
    );
}
