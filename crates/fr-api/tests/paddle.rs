//! Paddle against a real database:
//! `POST …/apps/{id}/actions/verify_credentials`,
//! `POST …/apps/{id}/actions/apply_notification_settings` and the Paddle branch of
//! `GET …/apps/{id}/store_products` / `POST …/store_products/actions/import`.
//!
//! The Paddle transport is a fake that answers the API fixtures the TypeScript reads: two product
//! pages, a notification destination that is created, updated and recreated after a 404, a key
//! refused with `invalid_token`, and a 429. It records every request so the key, the environment
//! and the `Paddle-Version` header are asserted, and proves the key never appears in an answer.
//!
//! What it proves:
//! - the credential check writes `credentials_status` (`ok`/`failing`) and the message, and an
//!   `unreachable` answer only moves `credentials_checked_at`;
//! - the legacy key without a prefix is tried on live and then sandbox, and answers
//!   `environment: "sandbox"` when the sandbox accepts it;
//! - the notification destination: the POST body, the PATCH body without `type`, the saved
//!   `paddle_notification_setting_id`, the sealed webhook secret, and the 404 → new destination;
//! - the listing: one item per active price (name, duration, price, note, group) across two pages,
//!   and the import creating products from price ids.

use axum::Router;
use axum::body::Body;
use chrono::{DateTime, Utc};
use http::{Method, Request, StatusCode};
use serde_json::{Value, json};
use tower::ServiceExt;

use fr_api::{AppState, PaddleFuture, PaddleGateway};
use fr_db::Client;
use fr_db::Executor;
use fr_stores::paddle::api::{PaddleRequest, PaddleResponse};

use fr_test_support::{TestDb as Database, connect_ready};

const NOW: &str = "2026-09-01T12:00:00Z";
const SEED: &str = include_str!("sqlite/paddle_seed.sql");

const HOST: &str = "api.example.test";
const ADMIN: Option<&str> = Some("fr_session=sess_paddle");

const SANDBOX_KEY: &str =
    "pdl_sdbx_apikey_01testonlyfullrevenuefake_00testonlysecret0000000000_abc";
/// The key from before Paddle's prefix format: live refuses it, sandbox accepts it.
const LEGACY_KEY: &str = "01234567890123456789012345678901234567890123456789";
const BAD_KEY: &str = "pdl_live_apikey_01testonlyfullrevenuebadk_00testonlysecret0000000000_def";
const DOWN_KEY: &str = "pdl_live_apikey_01testonlyfullrevenuedwn_00testonlysecret0000000000_ghi";

fn ts(value: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(value)
        .unwrap_or_else(|error| panic!("{value}: {error}"))
        .with_timezone(&Utc)
}

fn ms(value: &str) -> Value {
    json!(ts(value).timestamp_millis())
}

async fn send(
    router: &Router,
    method: Method,
    path: &str,
    body: Option<&Value>,
) -> (StatusCode, Value) {
    let mut request = Request::builder()
        .method(method)
        .uri(path)
        .header(http::header::HOST, HOST)
        .header(http::header::COOKIE, ADMIN.expect("a session"));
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
    send(router, Method::POST, path, Some(&body)).await
}

fn error(kind: &str, message: &str, retryable: bool) -> Value {
    json!({
        "object": "error",
        "type": kind,
        "message": message,
        "doc_url": format!(
            "https://github.com/fullappio/fullrevenue/blob/main/apps/site-rust/static/docs/api/errors.md#{}",
            kind.replace('_', "-")
        ),
        "retryable": retryable,
    })
}

// ---- The fake Paddle API ----------------------------------------------------------------------

/// The recorded fixtures, keyed by the API key the request carries.
fn answer(request: &PaddleRequest) -> (u16, Value) {
    let path = request.path();
    if request.api_key == BAD_KEY {
        return (
            401,
            json!({"error": {"type": "request_error", "code": "invalid_token",
                              "detail": "The token is invalid"}}),
        );
    }
    if request.api_key == LEGACY_KEY && request.url.starts_with("https://api.paddle.com") {
        return (
            401,
            json!({"error": {"type": "request_error", "code": "invalid_token",
                              "detail": "The token is invalid"}}),
        );
    }
    if request.api_key == DOWN_KEY {
        return (
            429,
            json!({"error": {"type": "request_error", "code": "too_many_requests",
                              "detail": "Too many requests"}}),
        );
    }
    if path.starts_with("/event-types") {
        return (
            200,
            json!({"data": [], "meta": {"pagination": {"has_more": false}}}),
        );
    }
    if path.starts_with("/products?per_page=1") || path.starts_with("/subscriptions?per_page=1") {
        return (
            200,
            json!({"data": [], "meta": {"pagination": {"has_more": false}}}),
        );
    }
    if path.starts_with("/products?per_page=200") && path.contains("after=pro_team") {
        return (
            200,
            json!({
                "data": [
                    {"id": "pro_team", "name": "Team", "status": "active", "prices": [
                        {"id": "pri_team_yearly", "product_id": "pro_team", "name": "Yearly",
                         "description": null, "status": "active",
                         "billing_cycle": {"interval": "year", "frequency": 1},
                         "trial_period": {"interval": "day", "frequency": 14},
                         "unit_price": {"amount": "19900", "currency_code": "USD"}}
                    ]}
                ],
                "meta": {"pagination": {"has_more": false, "next": null}}
            }),
        );
    }
    if path.starts_with("/products?per_page=200") {
        return (
            200,
            json!({
                "data": [
                    {"id": "pro_1", "name": "Pro", "status": "active", "prices": [
                        {"id": "pri_monthly", "product_id": "pro_1", "name": "Monthly", "status": "active",
                         "billing_cycle": {"interval": "month", "frequency": 1},
                         "trial_period": null,
                         "unit_price": {"amount": "999", "currency_code": "usd"}},
                        {"id": "pri_archived", "product_id": "pro_1", "name": "Old", "status": "archived",
                         "billing_cycle": null, "trial_period": null,
                         "unit_price": {"amount": "499", "currency_code": "usd"}},
                        {"id": "pri_one_time", "product_id": "pro_1", "description": "Lifetime", "status": "active",
                         "billing_cycle": null, "trial_period": null,
                         "unit_price": {"amount": "4999", "currency_code": "usd"}}
                    ]},
                    {"id": "pro_empty", "name": "Empty", "status": "active", "prices": []}
                ],
                "meta": {"pagination": {
                    "has_more": true,
                    "next": "https://sandbox-api.paddle.com/products?per_page=200&after=pro_team"
                }}
            }),
        );
    }
    if path == "/notification-settings" && request.method == fr_stores::paddle::PaddleMethod::Post {
        return (
            201,
            json!({"data": {"id": "ntfset_new", "endpoint_secret_key": "pdl_ntfset_new_secret",
                             "destination": "https://api.example.test/v1/notifications/paddle/app_paddle",
                             "active": true}}),
        );
    }
    if path == "/notification-settings/ntfset_gone" {
        return (
            404,
            json!({"error": {"type": "request_error", "code": "entity_not_found",
                              "detail": "Notification setting not found"}}),
        );
    }
    if path.starts_with("/notification-settings/") {
        return (
            200,
            json!({"data": {"id": path.rsplit('/').next().unwrap_or_default(),
                             "destination": "https://api.example.test/v1/notifications/paddle/app_paddle",
                             "active": true}}),
        );
    }
    (
        404,
        json!({"error": {"type": "request_error", "code": "not_found", "detail": "no fixture"}}),
    )
}

/// A gateway over [`answer`] that keeps every request.
struct Fake {
    requests: std::sync::Mutex<Vec<PaddleRequest>>,
}

impl Fake {
    fn new() -> Self {
        Self {
            requests: std::sync::Mutex::new(Vec::new()),
        }
    }

    fn requests(&self) -> Vec<PaddleRequest> {
        self.requests.lock().unwrap().clone()
    }
}

impl PaddleGateway for Fake {
    fn send<'a>(&'a self, request: PaddleRequest) -> PaddleFuture<'a> {
        self.requests.lock().unwrap().push(request.clone());
        let (status, body) = answer(&request);
        Box::pin(async move { Ok(PaddleResponse::json(status, body.to_string())) })
    }
}

fn state(url: &str, fake: &std::sync::Arc<Fake>) -> AppState {
    AppState::with_clock(url, ts(NOW)).with_paddle_gateway(fake.clone())
}

fn base(app: &str) -> String {
    format!("/v2/projects/proj_paddle/apps/{app}")
}

/// The stored row the check and the Apply write, as JSON the assertions read.
async fn app_row(client: &Client, app: &str) -> Value {
    let row = client
        .query_one(
            "select credentials, secrets, secret_hints, credentials_status, credentials_error, \
                    credentials_checked_at from apps where id = $1",
            &[&app],
        )
        .await
        .expect("the app row");
    json!({
        "credentials": row.get::<_, Value>("credentials"),
        "secrets": row.get::<_, Option<String>>("secrets"),
        "secret_hints": row.get::<_, Value>("secret_hints"),
        "credentials_status": row.get::<_, Option<String>>("credentials_status"),
        "credentials_error": row.get::<_, Option<String>>("credentials_error"),
        "credentials_checked_at": row
            .get::<_, Option<DateTime<Utc>>>("credentials_checked_at")
            .map(|at| at.timestamp_millis()),
    })
}

// ---- Tests ------------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn paddle_checks_notifications_and_listing_match_the_typescript() {
    let database = Database::start("").await;
    let url = database.url();
    let client = connect_ready(&url).await;
    client
        .batch_execute(SEED)
        .await
        .expect("seed the Paddle fixture");
    drop(client);
    let fake = std::sync::Arc::new(Fake::new());
    let router = fr_api::router_with_state(state(&url, &fake));
    let client = connect_ready(&url).await;

    // ---- The credential check: a sandbox key ---------------------------------------------
    let (status, body) = post(
        &router,
        &format!("{}/actions/verify_credentials", base("app_paddle")),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["object"], json!("credentials_check"));
    assert_eq!(body["app_id"], json!("app_paddle"));
    assert_eq!(body["store"], json!("paddle"));
    assert_eq!(body["status"], json!("valid"));
    assert_eq!(body["valid"], json!(true));
    assert_eq!(body["environment"], json!("sandbox"));
    assert_eq!(body["message"], json!("Paddle accepted the sandbox key."));
    assert_eq!(body["checked_at"], ms(NOW));

    let row = app_row(&client, "app_paddle").await;
    assert_eq!(row["credentials_status"], json!("ok"));
    assert_eq!(row["credentials_error"], Value::Null);
    assert_eq!(
        row["credentials_checked_at"],
        json!(ts(NOW).timestamp_millis())
    );
    // The key went to the sandbox API with Paddle's headers, and never into an answer.
    let checked = fake.requests();
    assert_eq!(checked.len(), 3, "{checked:?}");
    assert_eq!(checked[0].method, fr_stores::paddle::PaddleMethod::Get);
    assert_eq!(checked[0].path(), "/event-types");
    assert_eq!(checked[1].path(), "/products?per_page=1");
    assert_eq!(checked[2].path(), "/subscriptions?per_page=1");
    assert!(
        checked
            .iter()
            .all(|request| request.url.starts_with("https://sandbox-api.paddle.com"))
    );
    assert_eq!(
        checked[0].headers()[2],
        ("paddle-version".to_owned(), "1".to_owned())
    );
    assert!(!body.to_string().contains(SANDBOX_KEY));

    // ---- A legacy key: live refuses, sandbox accepts -------------------------------------
    let (status, body) = post(
        &router,
        &format!("{}/actions/verify_credentials", base("app_paddle_legacy")),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["status"], json!("valid"));
    assert_eq!(body["environment"], json!("sandbox"));
    assert_eq!(body["message"], json!("Paddle accepted the sandbox key."));

    // ---- A refused key: `failing` and the message ----------------------------------------
    let (status, body) = post(
        &router,
        &format!("{}/actions/verify_credentials", base("app_paddle_bad")),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["status"], json!("invalid"));
    assert_eq!(
        body["message"],
        json!(
            "Paddle rejected the key (invalid_token). Check that it is a live key and not revoked or expired."
        )
    );
    let row = app_row(&client, "app_paddle_bad").await;
    assert_eq!(row["credentials_status"], json!("failing"));
    assert_eq!(
        row["credentials_error"],
        json!(
            "Paddle rejected the key (invalid_token). Check that it is a live key and not revoked or expired."
        )
    );

    // ---- A 429: unreachable, and only the check time moves -------------------------------
    let (status, body) = post(
        &router,
        &format!("{}/actions/verify_credentials", base("app_paddle_down")),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["status"], json!("unreachable"));
    assert_eq!(
        body["message"],
        json!("Paddle could not be reached. Try again in a minute.")
    );
    let row = app_row(&client, "app_paddle_down").await;
    assert_eq!(row["credentials_status"], Value::Null);
    assert_eq!(row["credentials_error"], Value::Null);
    assert_eq!(
        row["credentials_checked_at"],
        json!(ts(NOW).timestamp_millis())
    );

    // ---- No key: the refusal names the missing key ---------------------------------------
    let (status, body) = post(
        &router,
        &format!("{}/actions/verify_credentials", base("app_paddle_nokey")),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["status"], json!("invalid"));
    assert_eq!(
        body["message"],
        json!("No Paddle API key yet. Create one in Paddle → Developer tools → Authentication.")
    );

    // ---- Apply in Paddle: a destination is created, its secret sealed --------------------
    let before = fake.requests().len();
    let (status, body) = post(
        &router,
        &format!("{}/actions/apply_notification_settings", base("app_paddle")),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["object"], json!("notification_settings"));
    assert_eq!(body["store"], json!("paddle"));
    assert_eq!(body["notification_setting_id"], json!("ntfset_new"));
    assert_eq!(
        body["destination"],
        json!(format!("https://{HOST}/v1/notifications/paddle/app_paddle"))
    );
    assert_eq!(body["subscribed_events"].as_array().map(Vec::len), Some(17));
    assert_eq!(body["secret_saved"], json!(true));
    let created = fake.requests();
    let create = &created[before];
    assert_eq!(create.method, fr_stores::paddle::PaddleMethod::Post);
    assert_eq!(create.path(), "/notification-settings");
    let sent: Value = serde_json::from_str(create.body.as_deref().expect("a body")).expect("json");
    assert_eq!(sent["type"], json!("url"));
    assert_eq!(sent["description"], json!("FullRevenue Paddle"));
    assert_eq!(sent["api_version"], json!(1));
    assert_eq!(sent["include_sensitive_fields"], json!(false));
    assert_eq!(sent["traffic_source"], json!("all"));
    assert_eq!(sent["subscribed_events"][0], json!("subscription.created"));
    assert_eq!(
        sent["destination"],
        json!(format!("https://{HOST}/v1/notifications/paddle/app_paddle"))
    );
    let row = app_row(&client, "app_paddle").await;
    assert_eq!(
        row["credentials"]["paddle_notification_setting_id"],
        json!("ntfset_new")
    );
    // The dashboard only learns that the secret is set; the value is sealed with the app.
    assert_eq!(row["secret_hints"]["paddle_webhook_secret"], json!("set"));
    assert!(row["secret_hints"]["paddle_api_key"].as_str().is_some());
    let sealed = row["secrets"].as_str().expect("a sealed map");
    assert!(
        sealed.starts_with("plain:"),
        "a server without an encryption key stores the plain form: {row}"
    );
    let stored = fr_secrets::unseal(Some(sealed), None).expect("the sealed map opens");
    assert_eq!(
        stored.get("paddle_webhook_secret").map(String::as_str),
        Some("pdl_ntfset_new_secret")
    );
    assert_eq!(
        stored.get("paddle_api_key").map(String::as_str),
        Some(SANDBOX_KEY)
    );
    assert_eq!(row["credentials"].get("paddle_api_key"), None);

    // ---- A second Apply updates the same destination (PATCH, no `type`) -----------------
    let before = fake.requests().len();
    let (status, body) = post(
        &router,
        &format!("{}/actions/apply_notification_settings", base("app_paddle")),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["notification_setting_id"], json!("ntfset_new"));
    let patched = fake.requests();
    let patch = &patched[before];
    assert_eq!(patch.method, fr_stores::paddle::PaddleMethod::Patch);
    assert_eq!(patch.path(), "/notification-settings/ntfset_new");
    let sent: Value = serde_json::from_str(patch.body.as_deref().expect("a body")).expect("json");
    assert_eq!(sent.get("type"), None, "type is immutable: {sent}");
    assert_eq!(sent["active"], json!(true));

    // ---- A destination deleted in Paddle is created again -------------------------------
    let before = fake.requests().len();
    let (status, body) = post(
        &router,
        &format!(
            "{}/actions/apply_notification_settings",
            base("app_paddle_gone")
        ),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["notification_setting_id"], json!("ntfset_new"));
    let recreated = fake.requests();
    assert_eq!(
        recreated[before].method,
        fr_stores::paddle::PaddleMethod::Patch
    );
    assert_eq!(
        recreated[before].path(),
        "/notification-settings/ntfset_gone"
    );
    assert_eq!(
        recreated[before + 1].method,
        fr_stores::paddle::PaddleMethod::Post
    );

    // ---- A refused key names Notification settings ---------------------------------------
    let (status, body) = post(
        &router,
        &format!(
            "{}/actions/apply_notification_settings",
            base("app_paddle_bad")
        ),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["type"], json!("store_error"));
    assert_eq!(
        body["message"],
        json!(
            "Paddle refused (invalid_token): The token is invalid. The API key needs write access to Notification settings."
        )
    );
    assert_eq!(body["retryable"], json!(false));

    // ---- The listing: one item per active price, across two pages ------------------------
    let before = fake.requests().len();
    let (status, body) = send(
        &router,
        Method::GET,
        &format!("{}/store_products", base("app_paddle")),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["object"], json!("list"));
    assert_eq!(body["store"], json!("paddle"));
    assert_eq!(body["warnings"], json!([]));
    let items = body["items"].as_array().expect("items");
    assert_eq!(items.len(), 3, "{body}");
    assert_eq!(items[0]["store_identifier"], json!("pri_monthly"));
    assert_eq!(items[0]["type"], json!("subscription"));
    assert_eq!(items[0]["display_name"], json!("Pro (Monthly)"));
    assert_eq!(items[0]["duration"], json!("P1M"));
    assert_eq!(items[0]["store_state"], json!("ACTIVE"));
    assert_eq!(items[0]["group"], json!({"id": "pro_1", "name": "Pro"}));
    assert_eq!(
        items[0]["price"],
        json!({"amount_micros": 9_990_000, "currency": "USD"})
    );
    assert_eq!(items[0]["note"], Value::Null);
    assert_eq!(items[0]["in_catalog"], json!(true));
    assert_eq!(items[0]["product_id"], json!("prod_paddle_monthly"));
    assert_eq!(items[1]["store_identifier"], json!("pri_one_time"));
    assert_eq!(items[1]["type"], json!("non_consumable"));
    assert_eq!(items[1]["display_name"], json!("Pro (Lifetime)"));
    assert_eq!(items[1]["duration"], Value::Null);
    assert_eq!(
        items[1]["price"],
        json!({"amount_micros": 49_990_000, "currency": "USD"})
    );
    assert_eq!(
        items[1]["note"],
        json!(
            "One-time price: imported as non-consumable. Change it to consumable after importing if it can be bought again."
        )
    );
    assert_eq!(items[1]["in_catalog"], json!(false));
    assert_eq!(
        items[2]["store_identifier"],
        json!("pri_team_yearly"),
        "the second page is listed"
    );
    assert_eq!(items[2]["display_name"], json!("Team"));
    assert_eq!(items[2]["duration"], json!("P1Y"));
    assert_eq!(items[2]["note"], json!("Free trial: 14 days."));
    assert_eq!(items[2]["group"], json!({"id": "pro_team", "name": "Team"}));
    let listed = fake.requests();
    assert_eq!(
        listed[before].path(),
        "/products?per_page=200&status=active&include=prices"
    );
    assert_eq!(
        listed[before + 1].url,
        "https://sandbox-api.paddle.com/products?per_page=200&after=pro_team"
    );

    // ---- The import creates products from price ids --------------------------------------
    let (status, body) = post(
        &router,
        &format!("{}/store_products/actions/import", base("app_paddle")),
        json!({"store_identifiers": ["pri_monthly", "pri_one_time"]}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    // `pri_monthly` is already the catalog product the seed created; only `pri_one_time` is new.
    let created = body["created"].as_array().expect("created");
    assert_eq!(created.len(), 1, "{body}");
    assert_eq!(created[0]["store_identifier"], json!("pri_one_time"));
    assert_eq!(created[0]["type"], json!("non_consumable"));
    assert_eq!(created[0]["display_name"], json!("Pro (Lifetime)"));
    assert_eq!(created[0]["one_time"], json!({"is_consumable": false}));
    let existing = body["existing"].as_array().expect("existing");
    assert_eq!(existing.len(), 1, "{body}");
    assert_eq!(existing[0]["id"], json!("prod_paddle_monthly"));
    assert_eq!(body["failed"], json!([]));

    // A second import finds both products already in the catalog.
    let (status, body) = post(
        &router,
        &format!("{}/store_products/actions/import", base("app_paddle")),
        json!({"store_identifiers": ["pri_monthly", "pri_one_time"]}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["created"], json!([]));
    assert_eq!(body["existing"].as_array().map(Vec::len), Some(2));

    // ---- A key Paddle refuses is a credentials refusal of the listing -------------------
    let (status, body) = send(
        &router,
        Method::GET,
        &format!("{}/store_products", base("app_paddle_bad")),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(
        body,
        error(
            "unprocessable_entity_error",
            "Paddle refused the API key (invalid_token). Listing products needs read access to Products and Prices. Paddle said: The token is invalid",
            false
        )
    );

    // ---- A key that is down is a retryable store problem --------------------------------
    let (status, body) = send(
        &router,
        Method::GET,
        &format!("{}/store_products", base("app_paddle_down")),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(
        body,
        error(
            "store_error",
            "Paddle could not be reached: Too many requests",
            true
        )
    );

    // Every request carried a key and none of them a redirect.
    assert!(
        fake.requests()
            .iter()
            .all(|request| !request.api_key.is_empty())
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_deployment_without_a_paddle_transport_never_invents_an_answer() {
    let database = Database::start("").await;
    let url = database.url();
    let client = connect_ready(&url).await;
    client
        .batch_execute(SEED)
        .await
        .expect("seed the Paddle fixture");
    drop(client);
    let router = fr_api::router_with_state(AppState::with_clock(&url, ts(NOW)));

    let (status, body) = post(
        &router,
        &format!("{}/actions/verify_credentials", base("app_paddle")),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["status"], json!("unreachable"));
    assert_eq!(
        body["message"],
        json!("Paddle could not be reached. Try again in a minute.")
    );

    let (status, body) = send(
        &router,
        Method::GET,
        &format!("{}/store_products", base("app_paddle")),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(
        body,
        error(
            "store_error",
            "No Paddle transport is configured for this deployment.",
            true
        )
    );

    let (status, body) = post(
        &router,
        &format!("{}/actions/apply_notification_settings", base("app_paddle")),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(
        body["message"],
        json!("Paddle could not be reached: this server has no Paddle transport.")
    );
    assert_eq!(body["retryable"], json!(true));
}
