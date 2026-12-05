//! The app setup actions against a real database.
//!
//! One throwaway database per test ([`TestDb`]: a temp SQLite file with the generated schema),
//! seeded with [`SEED`], called through a router that merges [`super::routes()`].
//!
//! What it proves: the StoreKit configuration file's exact shape and its App Store rule, the mass
//! extension request and its status over the Apple seam (a fake gateway), the credential check's
//! answers and its recording (`credentials_status`), a body override never writing, the App Store
//! Connect key's format checks, the store import's guards and the sample app's platform errors.

use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::Body;
use chrono::{DateTime, Utc};
use http::{Method, Request, StatusCode};
use serde_json::{Value, json};
use tower::ServiceExt;

use crate::AppState;
use crate::apple_client::{AppleFuture, AppleGateway};
use fr_db::Executor;
use fr_stores::apple::api::{AppleRequest, AppleResponse};
use fr_test_support::{TestDb, connect_ready};

const SEED: &str = include_str!("../tests/sqlite/apps_setup_seed.sql");
const NOW: &str = "2026-09-01T12:00:00Z";
const ADMIN: &str = "fr_session=sess_apps";

/// A valid P-256 PKCS#8 key, so the App Store JWT signs (the key's team does not matter to the fake).
const P8: &str = "-----BEGIN PRIVATE KEY-----\n\
MIGHAgEAMBMGByqGSM49AgEGCCqGSM49AwEHBG0wawIBAQQggZRkW9wHWIYGL10R\n\
tfgrN4yXO+HlW66eGThmYfVytGChRANCAAT9sMacZbhmMfBagdKTmAAwGdnhjTkw\n\
bRMhEJB9tQSQ4hiLmO5AQW2/U50x9TQ/PxKTAYp+bKpch7iJtfhsRqx6\n\
-----END PRIVATE KEY-----";

/// The Apple seam: answers the configured status and records every request.
struct FakeApple {
    status: u16,
    body: String,
    requests: Mutex<Vec<AppleRequest>>,
}

impl FakeApple {
    fn new(status: u16, body: impl Into<String>) -> Arc<Self> {
        Arc::new(Self {
            status,
            body: body.into(),
            requests: Mutex::new(Vec::new()),
        })
    }

    fn calls(&self) -> Vec<AppleRequest> {
        self.requests.lock().unwrap().clone()
    }
}

impl AppleGateway for FakeApple {
    fn send<'a>(&'a self, request: AppleRequest) -> AppleFuture<'a> {
        self.requests.lock().unwrap().push(request);
        let status = self.status;
        let body = self.body.clone();
        Box::pin(async move {
            Ok(AppleResponse {
                status,
                body,
                retry_after: None,
            })
        })
    }
}

async fn call(
    app: &Router,
    method: Method,
    path: &str,
    body: Option<Value>,
    cookie: Option<&str>,
) -> (StatusCode, Value) {
    let mut request = Request::builder().method(method).uri(path);
    if let Some(cookie) = cookie {
        request = request.header("cookie", cookie);
    }
    let body = match body {
        None => Body::empty(),
        Some(body) => {
            request = request.header("content-type", "application/json");
            Body::from(body.to_string())
        }
    };
    let response = app
        .clone()
        .oneshot(request.body(body).expect("request"))
        .await
        .expect("response");
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or_else(|_| json!(String::from_utf8_lossy(&bytes)))
    };
    (status, body)
}

async fn post(app: &Router, path: &str, body: Value) -> (StatusCode, Value) {
    call(app, Method::POST, path, Some(body), Some(ADMIN)).await
}

async fn get(app: &Router, path: &str) -> (StatusCode, Value) {
    call(app, Method::GET, path, None, Some(ADMIN)).await
}

/// A download: its status, headers and raw bytes (the JSON helper would decode the zip as text).
async fn get_bytes(app: &Router, path: &str) -> (StatusCode, http::HeaderMap, Vec<u8>) {
    let request = Request::builder()
        .method(Method::GET)
        .uri(path)
        .header("cookie", ADMIN);
    let response = app
        .clone()
        .oneshot(request.body(Body::empty()).expect("request"))
        .await
        .expect("response");
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    (status, headers, bytes.to_vec())
}

async fn start() -> (TestDb, String) {
    // The seed keeps `__P8__` where the App Store key belongs. The TypeScript's Postgres seed reads
    // it as the `text` argument of `jsonb_build_object`; SQLite reads the credentials column as
    // JSON text, where a raw newline inside a string is invalid, so the key's newlines are escaped.
    let seed = SEED.replace("\"__P8__\"", &format!("\"{}\"", P8.replace('\n', "\\n")));
    let database = TestDb::start(&seed).await;
    let url = database.url();
    (database, url)
}

fn router(url: &str, apple: Option<Arc<dyn AppleGateway>>) -> Router {
    let now = DateTime::parse_from_rfc3339(NOW)
        .expect("clock")
        .with_timezone(&Utc);
    let mut state = AppState::new(Some(url.to_owned()), move || now)
        .with_api_url(Some("https://up.vocostar.com".to_owned()));
    if let Some(apple) = apple {
        state = state.with_apple_gateway(apple);
    }
    Router::new()
        .merge(super::routes())
        .merge(crate::store_products::routes())
        .with_state(state)
}

#[tokio::test]
async fn store_kit_config_matches_the_typescript() {
    let (_database, url) = start().await;
    let app = router(&url, None);

    let (status, body) = get(&app, "/v2/projects/proj_apps/apps/app_ios/store_kit_config").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["object"], "store_kit_config_file");
    let contents = &body["contents"];
    assert_eq!(contents["version"], json!({"major": 4, "minor": 0}));
    assert_eq!(contents["nonRenewingSubscriptions"], json!([]));
    assert_eq!(contents["settings"], json!({}));
    let products = contents["products"].as_array().expect("products");
    assert_eq!(products.len(), 1, "{products:?}");
    assert_eq!(products[0]["productID"], "coins_100");
    assert_eq!(products[0]["type"], "Consumable");
    assert_eq!(products[0]["displayPrice"], "2.99");
    assert_eq!(products[0]["referenceName"], "100 Coins");
    assert_eq!(
        products[0]["localizations"],
        json!([{"description": "100 Coins", "displayName": "100 Coins", "locale": "en_US"}])
    );
    let groups = contents["subscriptionGroups"].as_array().expect("groups");
    assert_eq!(groups.len(), 1);
    assert_eq!(groups[0]["name"], "Apps iOS");
    let subscriptions = groups[0]["subscriptions"]
        .as_array()
        .expect("subscriptions");
    assert_eq!(subscriptions.len(), 1);
    assert_eq!(subscriptions[0]["productID"], "pro_monthly");
    assert_eq!(subscriptions[0]["recurringSubscriptionPeriod"], "P1M");
    assert_eq!(subscriptions[0]["type"], "RecurringSubscription");
    assert_eq!(subscriptions[0]["groupNumber"], 1);
    assert_eq!(subscriptions[0]["subscriptionGroupID"], groups[0]["id"]);

    let (status, body) = get(
        &app,
        "/v2/projects/proj_apps/apps/app_play/store_kit_config",
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body["message"],
        "A StoreKit configuration file is only available for App Store apps."
    );
    assert_eq!(body["param"], "app_id");
}

#[tokio::test]
async fn mass_extension_requests_and_reads_back_a_status() {
    let (_database, url) = start().await;
    let apple = FakeApple::new(
        200,
        json!({
            "requestIdentifier": "ig",
            "complete": true,
            "completeDate": 1788000000000_i64,
            "succeededCount": 12,
            "failedCount": 1
        })
        .to_string(),
    );
    let app = router(&url, Some(apple.clone()));

    let (status, body) = post(
        &app,
        "/v2/projects/proj_apps/apps/app_ios/actions/mass_extend",
        json!({
            "product_id": "pro_monthly",
            "extend_by_days": 7,
            "extend_reason_code": "customer_satisfaction",
            "storefront_country_codes": ["USA", "FRA"]
        }),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    assert_eq!(body["object"], "subscription_mass_extension");
    assert_eq!(body["app_id"], "app_ios");
    assert_eq!(body["product_id"], "pro_monthly");
    assert_eq!(body["environment"], "production");
    assert_eq!(body["extend_by_days"], 7);
    assert_eq!(body["extend_reason_code"], "customer_satisfaction");
    assert_eq!(body["storefront_country_codes"], json!(["USA", "FRA"]));
    assert_eq!(body["complete"], false);
    assert_eq!(body["completed_at"], Value::Null);
    assert_eq!(body["requested_at"], json!(1788264000000_i64));
    let requests = apple.calls();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].method, fr_stores::apple::AppleMethod::Post);
    assert!(
        requests[0]
            .url
            .ends_with("/inApps/v1/subscriptions/extend/mass")
    );
    let sent: Value =
        serde_json::from_str(requests[0].body.as_deref().expect("body")).expect("json");
    assert_eq!(sent["extendByDays"], 7);
    assert_eq!(sent["extendReasonCode"], 1);
    assert_eq!(sent["productId"], "pro_monthly");
    assert_eq!(sent["storefrontCountryCodes"], json!(["USA", "FRA"]));
    let id = body["id"].as_str().expect("id").to_owned();

    let (status, body) = get(
        &app,
        &format!("/v2/projects/proj_apps/apps/app_ios/mass_extensions/{id}?product_id=pro_monthly"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["object"], "subscription_mass_extension");
    assert_eq!(body["id"], id);
    assert_eq!(body["complete"], true);
    assert_eq!(body["completed_at"], json!(1788000000000_i64));
    assert_eq!(body["succeeded_count"], 12);
    assert_eq!(body["failed_count"], 1);

    let (status, body) = get(
        &app,
        &format!("/v2/projects/proj_apps/apps/app_ios/mass_extensions/{id}"),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["message"], "product_id is required.");

    // Apple does not know the request: a 404, not an empty status.
    let missing = FakeApple::new(404, "");
    let app = router(&url, Some(missing));
    let (status, body) = get(
        &app,
        "/v2/projects/proj_apps/apps/app_ios/mass_extensions/req_missing?product_id=pro_monthly",
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["message"], "Mass extension not found.");

    // Only App Store apps.
    let (status, body) = post(
        &app,
        "/v2/projects/proj_apps/apps/app_play/actions/mass_extend",
        json!({
            "product_id": "pro_monthly",
            "extend_by_days": 7,
            "extend_reason_code": "other"
        }),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        body["message"],
        "Mass extensions are only supported for App Store apps."
    );

    // The body's own rules.
    let (status, body) = post(
        &app,
        "/v2/projects/proj_apps/apps/app_ios/actions/mass_extend",
        json!({"product_id": "pro_monthly", "extend_by_days": 0, "extend_reason_code": "other"}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["type"], "parameter_error");
    let (status, body) = post(
        &app,
        "/v2/projects/proj_apps/apps/app_ios/actions/mass_extend",
        json!({"product_id": "pro_monthly", "extend_by_days": 7, "extend_reason_code": "nope"}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["param"], "extend_reason_code");
    let (status, _body) = post(
        &app,
        "/v2/projects/proj_apps/apps/app_ios/actions/mass_extend",
        json!({
            "product_id": "pro_monthly",
            "extend_by_days": 7,
            "extend_reason_code": "other",
            "storefront_country_codes": ["usa"]
        }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn credential_checks_answer_and_record() {
    let (_database, url) = start().await;
    // Apple accepts a transaction id it does not know: a 404 means the key was accepted.
    let apple = FakeApple::new(404, "");
    let app = router(&url, Some(apple));

    let (status, body) = post(
        &app,
        "/v2/projects/proj_apps/apps/app_ios/actions/verify_credentials",
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["object"], "credentials_check");
    assert_eq!(body["app_id"], "app_ios");
    assert_eq!(body["store"], "app_store");
    assert_eq!(body["status"], "valid");
    assert_eq!(body["valid"], true);
    assert_eq!(body["message"], "Apple accepted the in-app purchase key.");
    assert_eq!(body["key_id"], "ABC1234567");
    assert_eq!(body["checked_at"], json!(1788264000000_i64));
    let client = connect_ready(&url).await;
    let row = client
        .query_one(
            "select credentials_status, credentials_error, credentials_checked_at from apps \
             where id = 'app_ios'",
            &[],
        )
        .await
        .expect("app row");
    assert_eq!(row.get::<_, Option<String>>(0).as_deref(), Some("ok"));
    assert_eq!(row.get::<_, Option<String>>(1), None);
    assert!(row.get::<_, Option<DateTime<Utc>>>(2).is_some());

    // An app without a key says what to add; nothing is checked.
    let (status, body) = post(
        &app,
        "/v2/projects/proj_apps/apps/app_nokey/actions/verify_credentials",
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["status"], "invalid");
    assert_eq!(
        body["message"],
        "No in-app purchase key yet. Add the .p8 file, the key ID and the issuer ID."
    );

    // A body override is checked but never stored.
    let (status, body) = post(
        &app,
        "/v2/projects/proj_apps/apps/app_nokey/actions/verify_credentials",
        json!({"app_store": {
            "bundle_id": "com.example.nokey",
            "subscription_private_key": P8,
            "subscription_key_id": "ABC1234567",
            "subscription_key_issuer": "69a6de70-79a7-47e3-e053-5b8c7c11a4d1"
        }}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["status"], "valid");
    let row = client
        .query_one(
            "select credentials_status, credentials from apps where id = 'app_nokey'",
            &[],
        )
        .await
        .expect("app row");
    // The earlier no-key check recorded "failing"; the body's values were never stored.
    assert_eq!(row.get::<_, Option<String>>(0).as_deref(), Some("failing"));
    assert_eq!(row.get::<_, Value>(1), json!({}));

    // A malformed body member is the zod error, before anything is checked.
    let (status, body) = post(
        &app,
        "/v2/projects/proj_apps/apps/app_ios/actions/verify_credentials",
        json!({"app_store": {"bundle_id": 12}}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body["message"],
        "app_store.bundle_id: Expected string, received number"
    );
    assert_eq!(body["param"], "app_store.bundle_id");

    // Apple rejects the key in both environments.
    let rejected = FakeApple::new(401, "");
    let app = router(&url, Some(rejected.clone()));
    let (status, body) = post(
        &app,
        "/v2/projects/proj_apps/apps/app_ios/actions/verify_credentials",
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["status"], "invalid");
    assert_eq!(
        body["message"],
        "Apple rejected the key. Check that the key ID and issuer ID belong to this .p8 file and \
         that the key is an In-App Purchase key."
    );
    assert_eq!(rejected.calls().len(), 2, "production, then sandbox");
    let row = client
        .query_one(
            "select credentials_status, credentials_error from apps where id = 'app_ios'",
            &[],
        )
        .await
        .expect("app row");
    assert_eq!(row.get::<_, Option<String>>(0).as_deref(), Some("failing"));
    assert!(
        row.get::<_, Option<String>>(1)
            .expect("error")
            .starts_with("Apple rejected the key.")
    );
}

#[tokio::test]
async fn connect_key_format_checks_and_store_import_guards() {
    let (_database, url) = start().await;
    let app = router(&url, None);

    let (status, body) = post(
        &app,
        "/v2/projects/proj_apps/apps/app_ios/actions/verify_app_store_connect_key",
        json!({
            "bundle_id": "com.example.ios",
            "app_store_connect_api_key": P8,
            "app_store_connect_api_key_id": "lower",
            "app_store_connect_api_key_issuer": "69a6de70-79a7-47e3-e053-5b8c7c11a4d1"
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["object"], "credentials_check");
    assert_eq!(body["key"], "app_store_connect_api_key");
    assert_eq!(body["status"], "invalid");
    assert!(
        body["message"]
            .as_str()
            .expect("message")
            .starts_with("The key ID \"lower\" is not an App Store Connect key ID")
    );

    let (status, body) = post(
        &app,
        "/v2/projects/proj_apps/apps/app_play/actions/verify_app_store_connect_key",
        json!({
            "bundle_id": "com.example.play",
            "app_store_connect_api_key": P8,
            "app_store_connect_api_key_id": "ABC1234567",
            "app_store_connect_api_key_issuer": "69a6de70-79a7-47e3-e053-5b8c7c11a4d1"
        }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body["message"],
        "Only App Store and Mac App Store apps have an App Store Connect API key."
    );

    // The store import's guards, before any store call.
    let (status, body) = post(
        &app,
        "/v2/projects/proj_apps/apps/app_amazon/store_products/actions/import",
        json!({"store_identifiers": ["sku"]}),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        body["message"]
            .as_str()
            .expect("message")
            .starts_with("Amazon has no API that lists an app's in-app items")
    );

    let (status, body) = post(
        &app,
        "/v2/projects/proj_apps/apps/app_ios/store_products/actions/import",
        json!({"store_identifiers": []}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["param"], "store_identifiers");

    let (status, body) = post(
        &app,
        "/v2/projects/proj_apps/apps/app_ios/store_products/actions/import",
        json!({"store_identifiers": ["pro_monthly"], "entitlement_ids": ["ent_missing"]}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body["message"],
        "entitlement_ids: ent_missing is not an entitlement in this project."
    );

    // The sample app's platform rule, then the bundled example the route now answers with.
    let (status, body) = get(
        &app,
        "/v2/projects/proj_apps/apps/app_ios/sample_app?platform=web",
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body["message"],
        "platform must be one of ios, flutter, react_native for app_store apps."
    );
    let (status, body) = get(
        &app,
        "/v2/projects/proj_apps/apps/app_test/sample_app?platform=windows",
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["param"], "platform");
    assert_eq!(
        body["message"],
        "platform must be one of ios, android, flutter, react_native, web for test_store apps."
    );
    let (status, body) = get(&app, "/v2/projects/proj_apps/apps/app_amazon/sample_app").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["message"], "There is no sample app for amazon apps.");

    // The web sample of a Test Store app: this app's key, this server, the project's entitlement
    // when there is one, and only public values.
    let (status, headers, bytes) = get_bytes(
        &app,
        "/v2/projects/proj_apps/apps/app_test/sample_app?platform=web",
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers["content-type"], "application/zip");
    assert_eq!(
        headers["content-disposition"],
        "attachment; filename=\"fullrevenue-purchases-js-vite-apps-test.zip\""
    );
    assert_eq!(&bytes[..2], b"PK");
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).expect("a zip archive");
    let names: Vec<String> = archive.file_names().map(str::to_owned).collect();
    assert!(names.contains(&"purchases-js-vite/.env".to_owned()));
    assert!(names.contains(&"purchases-js-vite/src/fullrevenue.ts".to_owned()));
    let mut env = String::new();
    std::io::Read::read_to_string(
        &mut archive.by_name("purchases-js-vite/.env").expect("env"),
        &mut env,
    )
    .expect("env text");
    assert!(env.contains("VITE_FULLREVENUE_URL=https://up.vocostar.com\n"));
    assert!(env.contains("VITE_FULLREVENUE_API_KEY=test_apps_test\n"));
}
