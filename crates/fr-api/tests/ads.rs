//! The Ads integrations against a real database: AdMob OAuth (connect, finish, refresh), the AdMob
//! server-side verification callback, the SDK's reward poll, the test reward grant, the Apple Search
//! Ads name sync and the nightly benchmark job.
//!
//! Each test opens a temp SQLite file with the generated schema, seeds one or more projects and
//! calls the axum router with `tower::ServiceExt::oneshot`, exactly like the Worker adapter will.
//! Google and Apple are a fake `HttpTransport`: no test reaches the network.
//!
//! What it proves:
//! - `connect` answers Google's authorization URL and a nonce, stores only hashes of the state and
//!   nonce with their expiry, seals a project's client secret (`v1:`, never the plaintext), and
//!   answers the TypeScript's 400/422 for a bad client id, a missing secret and no OAuth client;
//! - `finish` exchanges the code, seals the refresh token, loads the account's ad units and their
//!   names, and refuses a reused state, another browser's nonce and an expired sign-in;
//! - `refresh` reloads the units (dropping the ones the account no longer lists) and answers 404
//!   for a project that never connected;
//! - the SSV callback verifies Google's ECDSA P-256 signature against its published keys, records
//!   the reward once per transaction (a replay grants nothing twice), and answers 400/403/503 for a
//!   malformed query, an unknown key, a bad signature and a key outage;
//! - an AdMob callback for an ad unit the project does not know records `failed/unknown_ad_unit`;
//! - the SDK poll is `pending` before the callback, `verified` with the reward after it, and
//!   `failed/user_mismatch` for another customer;
//! - the test reward grants in-app currency through the same path (idempotent on its client
//!   transaction id) and a promotional entitlement that customer info then grants;
//! - the Apple Search Ads sync signs its ES256 client secret, loads campaign and ad group names into
//!   the connection and into `customer_attribution`, and records Apple's failure on the connection;
//! - the benchmark job computes one project per call, then publishes k-anonymous peer groups, and
//!   does nothing before 02:00 UTC or when benchmarks are off;
//! - a key without the scope is 403 and an unknown key 401.

use std::collections::HashMap;

use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::Body;
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use chrono::{DateTime, Utc};
use http::{Method, Request, StatusCode};
use p256::ecdsa::signature::Signer as _;
use p256::ecdsa::{Signature, SigningKey, VerifyingKey};
use p256::pkcs8::EncodePublicKey;
use serde_json::{Value, json};
use tower::ServiceExt;

use fr_api::{
    AdsFuture, AdsTransport, AppState, BenchmarkJobReport, HttpRequest, HttpResponse, JobOptions,
    run_benchmark_job, run_benchmark_tick,
};
use fr_db::Client;

use fr_db::Executor;
use fr_test_support::{TestDb as TestDatabase, connect_ready};

/// 2026-09-01T12:00:00Z.
const NOW: &str = "2026-09-01T12:00:00Z";
const NOW_MS: i64 = 1_788_264_000_000;
/// Key A of `fr-secrets/vectors/vectors.json`.
const SECRET_KEY: &str = "AwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwM=";

// ---- Test database --------------------------------------------------------------------------

fn ts(value: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(value)
        .unwrap_or_else(|error| panic!("{value}: {error}"))
        .with_timezone(&Utc)
}

async fn migrated(_name: &str) -> (TestDatabase, String) {
    let database = TestDatabase::start("").await;
    let url = database.url();
    (database, url)
}

// ---- Fake Google and Apple ------------------------------------------------------------------

struct FakeReply {
    prefix: String,
    status: u16,
    body: String,
}

/// A fake outbound transport: replies by URL prefix and records every request.
#[derive(Default)]
struct FakeHttp {
    replies: Mutex<Vec<FakeReply>>,
    requests: Mutex<Vec<HttpRequest>>,
}

impl FakeHttp {
    fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    fn on(self: &Arc<Self>, prefix: &str, status: u16, body: Value) {
        self.replace(FakeReply {
            prefix: prefix.to_owned(),
            status,
            body: body.to_string(),
        });
    }

    /// Replaces every reply for a prefix with a failure, the way Apple starting to answer 500 does.
    fn raise(self: &Arc<Self>, prefix: &str, status: u16) {
        self.replace(FakeReply {
            prefix: prefix.to_owned(),
            status,
            body: "{}".to_owned(),
        });
    }

    fn replace(self: &Arc<Self>, reply: FakeReply) {
        let mut replies = self.replies.lock().expect("replies");
        replies.retain(|existing| existing.prefix != reply.prefix);
        replies.push(reply);
    }

    fn requests(&self) -> Vec<HttpRequest> {
        self.requests.lock().expect("requests").clone()
    }
}

impl AdsTransport for FakeHttp {
    fn send<'a>(&'a self, request: HttpRequest) -> AdsFuture<'a> {
        let reply = self
            .replies
            .lock()
            .expect("replies")
            .iter()
            .filter(|reply| request.url.starts_with(&reply.prefix))
            .max_by_key(|reply| reply.prefix.len())
            .map(|reply| (reply.status, reply.body.clone()))
            .unwrap_or((404, "{}".to_owned()));
        self.requests.lock().expect("requests").push(request);
        Box::pin(async move {
            Ok(HttpResponse {
                status: reply.0,
                body: reply.1,
                ms: 1,
            })
        })
    }
}

// ---- Requests -------------------------------------------------------------------------------

async fn call(
    router: &Router,
    method: Method,
    path: &str,
    key: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut request = Request::builder()
        .method(method)
        .uri(path)
        .header("host", "localhost");
    if let Some(key) = key {
        request = request.header("authorization", format!("Bearer {key}"));
    }
    let body = match body {
        Some(body) => {
            request = request.header("content-type", "application/json");
            Body::from(body.to_string())
        }
        None => Body::empty(),
    };
    let response = router
        .clone()
        .oneshot(request.body(body).expect("request"))
        .await
        .expect("axum never fails");
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .expect("body");
    let value = serde_json::from_slice(&bytes)
        .unwrap_or_else(|_| json!({ "raw": String::from_utf8_lossy(&bytes).into_owned() }));
    (status, value)
}

fn state(url: &str, now: DateTime<Utc>, fake: &Arc<FakeHttp>) -> AppState {
    AppState::with_clock(url, now)
        .with_encryption_key(Some(SECRET_KEY.to_owned()))
        .with_ads_transport(fake.clone())
}

// ---- Seeding --------------------------------------------------------------------------------

const ADMIN_KEY: &str = "sk_ads_admin_test";
const READ_KEY: &str = "sk_ads_read_test";

async fn seed_auth(client: &Client, projects: &[&str]) {
    for (index, project) in projects.iter().enumerate() {
        let id = (*project).to_owned();
        let name = format!("Project {index}");
        client
            .execute(
                "insert into projects (id, name) values ($1, $2)",
                &[&id, &name],
            )
            .await
            .expect("insert project");
    }
    for (id, project, key, permissions) in [
        (
            "key_ads_admin",
            projects[0],
            ADMIN_KEY,
            json!([
                "project_configuration:integrations:read",
                "project_configuration:integrations:read_write",
                "charts_metrics:overview:read",
                "charts_metrics:charts:read",
                "project_configuration:projects:read",
                "customer_information:purchases:read_write"
            ]),
        ),
        (
            "key_ads_read",
            projects[0],
            READ_KEY,
            json!(["project_configuration:integrations:read"]),
        ),
    ] {
        client
            .execute(
                "insert into api_keys (id, project_id, name, hash, prefix, permissions) \
                 values ($1, $2, $3, $4, $5, $6)",
                &[
                    &id,
                    &project,
                    &id,
                    &fr_db::models::sha256_hex(key),
                    &key[..10].to_owned(),
                    &permissions,
                ],
            )
            .await
            .expect("insert api key");
    }
    for (index, project) in projects.iter().enumerate() {
        let id = format!("app_ads_{index}");
        client
            .execute(
                "insert into apps (id, project_id, name, type, public_key) \
                 values ($1, $2, $3, 'app_store', $4)",
                &[&id, project, &id, &format!("appl_ads_{index}")],
            )
            .await
            .expect("insert app");
    }
}

async fn seed_reward_world(client: &Client, project: &str, kind: &str, code: &str) {
    client
        .execute(
            "insert into virtual_currencies (project_id, code, name) values ($1, 'gems', 'Gems')",
            &[&project],
        )
        .await
        .expect("insert currency");
    client
        .execute(
            "insert into entitlements (id, project_id, lookup_key, display_name) \
             values ($1, $2, 'pro', 'Pro')",
            &[&format!("ent_{project}"), &project],
        )
        .await
        .expect("insert entitlement");
    client
        .execute(
            "insert into ad_reward_rules (id, project_id, name, enabled, position, kind, \
             currency_code, amount, entitlement_id, duration_minutes) \
             values ($5, $1, 'Reward', true, 0, $2, $3, 5, $4, $6)",
            &[
                &project,
                &kind,
                &(if kind == "virtual_currency" {
                    Some(code)
                } else {
                    None
                }),
                &(if kind == "entitlement" {
                    Some("pro")
                } else {
                    None
                }),
                &format!("rule_{project}"),
                &(if kind == "entitlement" {
                    Some(60)
                } else {
                    None
                }),
            ],
        )
        .await
        .expect("insert reward rule");
}

// ---- AdMob: connect, finish, refresh --------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn admob_oauth_seals_state_and_syncs_units() {
    let (_database, url) = migrated("admob oauth").await;
    let client = connect_ready(&url).await;
    seed_auth(&client, &["proj_ads"]).await;
    let now = ts(NOW);
    let fake = FakeHttp::new();
    // The token exchange and the ad-unit pages.
    fake.on(
        "https://oauth2.googleapis.com/token",
        200,
        json!({ "refresh_token": "google-refresh-token", "access_token": "access-1" }),
    );
    fake.on(
        "https://admob.googleapis.com/v1/accounts",
        200,
        json!({
            "account": [
                { "name": "accounts/pub-123456", "publisherId": "pub-123456", "currencyCode": "USD" },
                { "name": "not-an-account" },
            ],
        }),
    );
    fake.on(
        "https://admob.googleapis.com/v1/accounts/pub-123456/adUnits",
        200,
        json!({
            "adUnits": [
                { "adUnitId": "ca-app-pub-1/111", "appId": "ca-app-pub-1~1", "displayName": "Rewarded", "adFormat": "REWARDED" },
                { "adUnitId": "ca-app-pub-1/222", "displayName": "Banner", "adFormat": "BANNER" },
            ],
        }),
    );

    // 1. No Google OAuth client: 422 with the TypeScript's message.
    let router = fr_api::router_with_state(state(&url, now, &fake));
    let path = "/v2/projects/proj_ads/ads/admob/connect";
    let (status, body) = call(
        &router,
        Method::POST,
        path,
        Some(ADMIN_KEY),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(
        body["message"],
        json!(
            "Connecting AdMob needs a Google OAuth client. Set FULLREVENUE_GOOGLE_OAUTH_CLIENT_ID and FULLREVENUE_GOOGLE_OAUTH_CLIENT_SECRET on the server, or enter your own client ID and secret."
        )
    );

    // 2. An unknown key is 401, a key without the write scope is 403.
    let (status, _) = call(
        &router,
        Method::POST,
        path,
        Some("sk_nope"),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _) = call(&router, Method::POST, path, Some(READ_KEY), Some(json!({}))).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // 3. A client id that is not Google's is 400 without naming a secret, or with one.
    let (status, body) = call(
        &router,
        Method::POST,
        path,
        Some(ADMIN_KEY),
        Some(json!({ "client_id": "not-google" })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["param"], json!("client_id"));

    // 4. A Google client id with no secret and none saved is 400.
    let (status, body) = call(
        &router,
        Method::POST,
        path,
        Some(ADMIN_KEY),
        Some(json!({ "client_id": "abc.apps.googleusercontent.com" })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["param"], json!("client_secret"));

    // 5. The project's own client: the URL, the nonce, the hashed pending state and the sealed secret.
    let (status, body) = call(
        &router,
        Method::POST,
        path,
        Some(ADMIN_KEY),
        Some(json!({
            "client_id": "abc.apps.googleusercontent.com",
            "client_secret": "project-oauth-secret",
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["object"], json!("admob_authorization"));
    let nonce = body["nonce"].as_str().expect("nonce").to_owned();
    assert_eq!(nonce.len(), 64);
    let url_text = body["url"].as_str().expect("url");
    assert!(
        url_text.starts_with("https://accounts.google.com/o/oauth2/v2/auth?"),
        "{url_text}"
    );
    assert!(
        url_text.contains("client_id=abc.apps.googleusercontent.com"),
        "{url_text}"
    );
    assert!(url_text.contains("response_type=code"));
    assert!(url_text.contains("access_type=offline"));
    assert!(url_text.contains("prompt=consent"));
    assert!(url_text.contains("include_granted_scopes=true"));
    assert!(url_text.contains("scope=https%3A%2F%2Fwww.googleapis.com%2Fauth%2Fadmob.readonly"));
    assert!(
        url_text
            .contains("redirect_uri=http%3A%2F%2Flocalhost%2Fv1%2Fads%2Fadmob%2Foauth%2Fcallback"),
        "{url_text}"
    );

    let row = client
        .query_one(
            "select settings, secrets from integrations where project_id = 'proj_ads' and kind = 'admob'",
            &[],
        )
        .await
        .expect("integration row");
    let settings: Value = row.get("settings");
    let pending = &settings["pending"];
    let state_token = url_text
        .split("state=")
        .nth(1)
        .and_then(|rest| rest.split('&').next())
        .expect("state");
    assert_eq!(pending["state"], json!(sha256_hex(state_token)));
    assert_eq!(pending["nonce"], json!(sha256_hex(&nonce)));
    assert_eq!(pending["until"], json!(NOW_MS + 600_000));
    assert!(state_token.starts_with("proj_ads."), "{state_token}");
    let sealed: String = row.get("secrets");
    assert!(sealed.starts_with("v1:"), "{sealed}");
    assert!(!sealed.contains("project-oauth-secret"), "{sealed}");
    let hint: String = row.get::<_, Value>("settings")["client_id"]
        .as_str()
        .expect("client id")
        .to_owned();
    assert_eq!(hint, "abc.apps.googleusercontent.com");

    // 6. finish: the token exchange, the sealed refresh token, the loaded ad units.
    let path = "/v2/projects/proj_ads/ads/admob/finish";
    let finish = json!({ "code": "the-code", "state": state_token, "nonce": nonce });
    let (status, body) = call(
        &router,
        Method::POST,
        path,
        Some(ADMIN_KEY),
        Some(finish.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["object"], json!("admob_connection"));
    assert_eq!(body["connected"], json!(true));
    assert_eq!(body["oauth_client"], json!("project"));
    assert_eq!(body["connected_at"], json!(NOW_MS));
    // Every account Google lists is kept, like `a.publisherId ?? a.name.slice(9)`.
    assert_eq!(
        body["accounts"],
        json!([
            { "id": "pub-123456", "currency": "USD" },
            { "id": "count", "currency": null },
        ])
    );
    assert_eq!(body["last_sync_error"], Value::Null);
    assert_eq!(body["last_sync_at"], json!(NOW_MS));
    let units = body["ad_units"].as_array().expect("units");
    assert_eq!(units.len(), 2);
    // The page lists them by display name.
    assert_eq!(units[0]["ad_unit_id"], json!("ca-app-pub-1/222"));
    assert_eq!(units[0]["name"], json!("Banner"));
    assert_eq!(units[0]["format"], json!("banner"));
    assert_eq!(units[0]["account_id"], json!("pub-123456"));
    assert_eq!(units[1]["name"], json!("Rewarded"));
    assert_eq!(units[1]["format"], json!("rewarded"));
    assert_eq!(
        body["redirect_uri"],
        json!("http://localhost/v1/ads/admob/oauth/callback")
    );
    assert_eq!(
        body["ssv_callback_url"],
        json!("http://localhost/v1/ads/admob/ssv")
    );

    let token_request = fake
        .requests()
        .into_iter()
        .find(|request| {
            request
                .url
                .starts_with("https://oauth2.googleapis.com/token")
        })
        .expect("token request");
    assert!(
        token_request.body.contains("grant_type=authorization_code"),
        "{}",
        token_request.body
    );
    assert!(
        token_request.body.contains("code=the-code"),
        "{}",
        token_request.body
    );
    assert!(
        token_request
            .body
            .contains("redirect_uri=http%3A%2F%2Flocalhost"),
        "{}",
        token_request.body
    );
    let row = client
        .query_one(
            "select settings, secrets, secret_hints from integrations where project_id = 'proj_ads' and kind = 'admob'",
            &[],
        )
        .await
        .expect("integration row");
    let settings: Value = row.get("settings");
    assert_eq!(settings["pending"], Value::Null);
    assert_eq!(settings["last_sync_error"], Value::Null);
    assert_eq!(settings["ad_unit_count"], json!(2));
    let sealed: String = row.get("secrets");
    assert!(sealed.starts_with("v1:"));
    assert!(!sealed.contains("google-refresh-token"));
    let hints: Value = row.get("secret_hints");
    assert_eq!(hints["refresh_token"], json!("••••oken"));
    let units = client
        .query(
            "select ad_unit_id from ad_units where project_id = 'proj_ads'",
            &[],
        )
        .await
        .expect("units");
    assert_eq!(units.len(), 2);

    // 7. Google's redirect: the code goes to the AdMob page in the fragment, never the query.
    let callback = format!("/v1/ads/admob/oauth/callback?code=the-code&state={state_token}");
    let response = router
        .clone()
        .oneshot(
            Request::builder()
                .uri(&callback)
                .header("host", "localhost")
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("redirect");
    assert_eq!(response.status(), StatusCode::FOUND);
    assert_eq!(
        response.headers()["location"],
        format!(
            "http://localhost/projects/proj_ads/integrations/admob#admob_code=the-code&admob_state={state_token}"
        )
        .as_str()
    );
    assert_eq!(response.headers()["referrer-policy"], "no-referrer");
    assert_eq!(response.headers()["cache-control"], "no-store");
    let cancelled = router
        .clone()
        .oneshot(
            Request::builder()
                .uri("/v1/ads/admob/oauth/callback?error=access_denied&state=proj_ads.abc")
                .header("host", "localhost")
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("redirect");
    assert_eq!(cancelled.status(), StatusCode::FOUND);
    assert_eq!(
        cancelled.headers()["location"],
        "http://localhost/projects/proj_ads/integrations/admob?admob_error=Google%20sign-in%20was%20cancelled."
    );
    let invalid = router
        .clone()
        .oneshot(
            Request::builder()
                .uri("/v1/ads/admob/oauth/callback?code=c&state=bad%2Fstate")
                .header("host", "localhost")
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("redirect");
    assert_eq!(
        invalid.headers()["location"],
        "http://localhost/?admob_error=This%20AdMob%20sign-in%20link%20is%20not%20valid.%20Start%20again%20from%20the%20AdMob%20page."
    );

    // 8. The state is single use: a replay is 400 and consumes nothing more.
    let (status, body) = call(
        &router,
        Method::POST,
        path,
        Some(ADMIN_KEY),
        Some(finish.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        body["message"],
        json!("This AdMob sign-in link is not valid. Start again from the AdMob page.")
    );

    // 9. refresh: the account no longer lists the banner, so it goes.
    fake.on(
        "https://admob.googleapis.com/v1/accounts/pub-123456/adUnits",
        200,
        json!({
            "adUnits": [
                { "adUnitId": "ca-app-pub-1/111", "displayName": "Rewarded 2", "adFormat": "REWARDED" },
                { "adUnitId": "ca-app-pub-1/333", "displayName": "Native", "adFormat": "NATIVE" },
            ],
        }),
    );
    let path = "/v2/projects/proj_ads/ads/admob/refresh";
    let (status, body) = call(&router, Method::POST, path, Some(ADMIN_KEY), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let names: Vec<&str> = body["ad_units"]
        .as_array()
        .expect("units")
        .iter()
        .filter_map(|unit| unit["name"].as_str())
        .collect();
    assert_eq!(names, vec!["Native", "Rewarded 2"]);

    // 10. A project that never connected: a made-up state is 400.
    let (status, body) = call(
        &router,
        Method::POST,
        "/v2/projects/proj_ads/ads/admob/finish",
        Some(ADMIN_KEY),
        Some(json!({ "code": "x", "state": "proj_ads.deadbeef", "nonce": "n" })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

    // 11. A second project with no connection: refresh is 404 resource_missing.
    drop(client);
    let client = connect_ready(&url).await;
    client
        .execute(
            "insert into projects (id, name) values ('proj_alone', 'Alone')",
            &[],
        )
        .await
        .expect("project");
    client
        .execute(
            "insert into api_keys (id, project_id, name, hash, prefix, permissions) \
             values ('key_alone', 'proj_alone', 'alone', $1, 'sk_alone_', $2)",
            &[&fr_db::models::sha256_hex("sk_alone_test"), &json!(["*"])],
        )
        .await
        .expect("key");
    drop(client);
    let (status, body) = call(
        &router,
        Method::POST,
        "/v2/projects/proj_alone/ads/admob/refresh",
        Some("sk_alone_test"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body["type"], json!("resource_missing"));
}

fn sha256_hex(text: &str) -> String {
    use sha2::Digest as _;
    sha2::Sha256::digest(text.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

// ---- The SSV callback -----------------------------------------------------------------------

fn verifier_keys(signing: &SigningKey) -> Value {
    let der = VerifyingKey::from(signing)
        .to_public_key_der()
        .expect("spki")
        .as_bytes()
        .to_vec();
    json!({ "keys": [{ "keyId": 42, "base64": STANDARD.encode(der) }] })
}

/// The DER encoding of a P-256 signature's r‖s (`Signature::to_der` without the `der` feature).
fn signature_der(signature: &Signature) -> Vec<u8> {
    fn integer(bytes: &[u8]) -> Vec<u8> {
        let mut body = bytes.to_vec();
        while body.len() > 1 && body[0] == 0 {
            body.remove(0);
        }
        if body[0] & 0x80 != 0 {
            body.insert(0, 0);
        }
        let mut out = vec![0x02, body.len() as u8];
        out.extend(body);
        out
    }
    let bytes = signature.to_bytes();
    let mut body = integer(&bytes[..32]);
    body.extend(integer(&bytes[32..]));
    let mut out = vec![0x30, body.len() as u8];
    out.extend(body);
    out
}

fn percent_encode(value: &str) -> String {
    let mut out = String::new();
    for byte in value.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*byte as char)
            }
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

#[derive(Clone, Copy)]
struct SSVQuery<'a> {
    api_key: &'a str,
    client_transaction_id: &'a str,
    transaction_id: &'a str,
    ad_unit: &'a str,
    user_id: &'a str,
    reward_amount: i64,
}

fn signed_ssv(signing: &SigningKey, query: &SSVQuery<'_>) -> String {
    let custom = percent_encode(
        &json!({
            "api_key": query.api_key,
            "client_transaction_id": query.client_transaction_id,
        })
        .to_string(),
    );
    let message = format!(
        "ad_unit={}&custom_data={}&reward_amount={}&reward_item=coins&timestamp={}&transaction_id={}&user_id={}",
        percent_encode(query.ad_unit),
        custom,
        query.reward_amount,
        NOW_MS,
        percent_encode(query.transaction_id),
        percent_encode(query.user_id),
    );
    let signature: Signature = signing.sign(message.as_bytes());
    let encoded = URL_SAFE_NO_PAD.encode(signature_der(&signature));
    format!("/v1/ads/admob/ssv?{message}&signature={encoded}&key_id=42")
}

fn signing_key() -> SigningKey {
    SigningKey::from_slice(&[7u8; 32]).expect("valid scalar")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn admob_ssv_verifies_signature_and_grants_once() {
    let (_database, url) = migrated("admob ssv").await;
    let client = connect_ready(&url).await;
    seed_auth(&client, &["proj_ads"]).await;
    seed_reward_world(&client, "proj_ads", "virtual_currency", "gems").await;
    // A webhook: the currency grant's event is queued to it (`recordRawEvent` → `queueDeliveries`).
    client
        .execute(
            "insert into webhooks (id, project_id, name, url, signing_secret) \
             values ('wh_ads', 'proj_ads', 'Ads', 'https://hooks.test/ads', 'whsec_ads')",
            &[],
        )
        .await
        .expect("webhook");
    client
        .execute(
            "insert into ad_units (project_id, network, ad_unit_id, display_name) \
             values ('proj_ads', 'admob', 'ca-app-pub-1/111', 'Rewarded')",
            &[],
        )
        .await
        .expect("ad unit");
    drop(client);

    let now = ts(NOW);
    let fake = FakeHttp::new();
    let signing = signing_key();
    fake.on(
        "https://www.gstatic.com/admob/reward/verifier-keys.json",
        200,
        verifier_keys(&signing),
    );
    let router = fr_api::router_with_state(state(&url, now, &fake));
    let query = SSVQuery {
        api_key: "appl_ads_0",
        client_transaction_id: "ctx-alice-1",
        transaction_id: "txn-1",
        ad_unit: "ca-app-pub-1/111",
        user_id: "alice",
        reward_amount: 10,
    };
    let first = signed_ssv(&signing, &query);

    // 1. AdMob's "Verify URL" check: no parameters, 200.
    let (status, body) = call(&router, Method::GET, "/v1/ads/admob/ssv", None, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, json!({ "ok": true }));

    // 2. A query without the signature tail is 400.
    let (status, body) = call(
        &router,
        Method::GET,
        "/v1/ads/admob/ssv?user_id=alice",
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

    // 3. An unknown key id is 403 (the keys were fetched once and the id is not among them).
    let unknown = signed_ssv(&signing, &query).replace("key_id=42", "key_id=99");
    let (status, body) = call(&router, Method::GET, &unknown, None, None).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["error"], json!("Unknown key_id."));

    // 4. A tampered message is 403 with the signature message.
    let tampered = first.replace("user_id=alice", "user_id=mallory");
    let (status, body) = call(&router, Method::GET, &tampered, None, None).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["error"], json!("The signature is not valid."));

    // 5. The signed callback is recorded, and the rule grants 5 gems.
    let (status, body) = call(&router, Method::GET, &first, None, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, json!({ "ok": true, "recorded": true }));
    let client = connect_ready(&url).await;
    let balance: i32 = client
        .query_one(
            "select balance from virtual_currency_balances b join customers c on c.id = b.customer_id \
             where c.project_id = 'proj_ads' and c.original_app_user_id = 'alice' and b.code = 'gems'",
            &[],
        )
        .await
        .expect("balance")
        .get("balance");
    assert_eq!(balance, 5);
    let row = client
        .query_one(
            "select id, status, failure_reason, rewards, network_transaction_id, network, rule_id, is_sandbox \
             from ad_reward_verifications where project_id = 'proj_ads'",
            &[],
        )
        .await
        .expect("verification");
    assert_eq!(row.get::<_, String>("status"), "verified");
    assert_eq!(row.get::<_, Option<String>>("failure_reason"), None);
    assert_eq!(row.get::<_, String>("network"), "admob");
    assert_eq!(row.get::<_, String>("network_transaction_id"), "txn-1");
    assert_eq!(
        row.get::<_, Option<String>>("rule_id"),
        Some("rule_proj_ads".to_owned())
    );
    assert!(!row.get::<_, bool>("is_sandbox"));
    assert_eq!(
        row.get::<_, Value>("rewards"),
        json!([{ "type": "virtual_currency", "code": "gems", "amount": 5 }])
    );
    let transactions: i32 = client
        .query_one(
            "select count(*)::int as n from virtual_currency_transactions where project_id = 'proj_ads'",
            &[],
        )
        .await
        .expect("ledger")
        .get("n");
    assert_eq!(transactions, 1);
    // The reward's event names the ledger's idempotency key.
    let event = client
        .query_one(
            "select type, payload from events where project_id = 'proj_ads'",
            &[],
        )
        .await
        .expect("event");
    assert_eq!(
        event.get::<_, String>("type"),
        "VIRTUAL_CURRENCY_TRANSACTION"
    );
    let payload: Value = event.get("payload");
    assert_eq!(payload["api_version"], json!("1.0"));
    assert_eq!(payload["event"]["source"], json!("ad_reward"));
    assert_eq!(payload["event"]["subscriber_attributes"], json!({}));
    let queued: i64 = client
        .query_one(
            "select count(*) from webhook_deliveries d join events e on e.id = d.event_id \
             where d.webhook_id = 'wh_ads' and e.type = 'VIRTUAL_CURRENCY_TRANSACTION'",
            &[],
        )
        .await
        .expect("deliveries")
        .get(0);
    assert_eq!(queued, 1);
    drop(client);

    // 6. The SDK's poll: verified for the owner.
    let poll = "/v1/subscribers/alice/ads/reward_verifications/ctx-alice-1";
    let (status, body) = call(&router, Method::GET, poll, Some("appl_ads_0"), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({
            "status": "verified",
            "reward": { "type": "virtual_currency", "code": "gems", "amount": 5 },
            "more_rewards": [],
        })
    );
    // Another customer learns nothing about it.
    let (status, body) = call(
        &router,
        Method::GET,
        "/v1/subscribers/mallory/ads/reward_verifications/ctx-alice-1",
        Some("appl_ads_0"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["status"], json!("failed"));
    assert_eq!(body["failure_reason"], json!("user_mismatch"));
    // An unknown transaction is pending, and a bad key is 401.
    let (_, body) = call(
        &router,
        Method::GET,
        "/v1/subscribers/alice/ads/reward_verifications/nope",
        Some("appl_ads_0"),
        None,
    )
    .await;
    assert_eq!(body, json!({ "status": "pending" }));
    let (status, _) = call(&router, Method::GET, poll, Some("sk_nope"), None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // 7. Replaying the callback records nothing twice.
    let (status, body) = call(&router, Method::GET, &first, None, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, json!({ "ok": true, "recorded": true }));
    let client = connect_ready(&url).await;
    let rows: i32 = client
        .query_one(
            "select count(*)::int as n from ad_reward_verifications where project_id = 'proj_ads'",
            &[],
        )
        .await
        .expect("rows")
        .get("n");
    let ledgers: i32 = client
        .query_one(
            "select count(*)::int as n from virtual_currency_transactions where project_id = 'proj_ads'",
            &[],
        )
        .await
        .expect("ledgers")
        .get("n");
    assert_eq!((rows, ledgers), (1, 1));
    let balance: i32 = client
        .query_one(
            "select balance from virtual_currency_balances b join customers c on c.id = b.customer_id \
             where c.project_id = 'proj_ads' and c.original_app_user_id = 'alice'",
            &[],
        )
        .await
        .expect("balance")
        .get("balance");
    assert_eq!(balance, 5);
    drop(client);

    // 8. An unknown ad unit is recorded as failed, not granted.
    let unknown_unit = signed_ssv(
        &signing,
        &SSVQuery {
            ad_unit: "ca-app-pub-9/999",
            transaction_id: "txn-2",
            client_transaction_id: "ctx-bob-1",
            user_id: "bob",
            ..query
        },
    );
    let (status, body) = call(&router, Method::GET, &unknown_unit, None, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, json!({ "ok": true, "recorded": true }));
    let client = connect_ready(&url).await;
    let row = client
        .query_one(
            "select status, failure_reason from ad_reward_verifications where network_transaction_id = 'txn-2'",
            &[],
        )
        .await
        .expect("row");
    assert_eq!(row.get::<_, String>("status"), "failed");
    assert_eq!(
        row.get::<_, Option<String>>("failure_reason"),
        Some("unknown_ad_unit".to_owned())
    );
    drop(client);

    // 9. A custom_data that is not the SDK's token and an unknown api key answer 200 and record nothing.
    let message = format!(
        "ad_unit=x&custom_data={}&timestamp={}&transaction_id=txn-3&user_id=carol",
        percent_encode("not-json"),
        NOW_MS
    );
    let signature: Signature = signing.sign(message.as_bytes());
    let path = format!(
        "/v1/ads/admob/ssv?{message}&signature={}&key_id=42",
        URL_SAFE_NO_PAD.encode(signature_der(&signature))
    );
    let (status, body) = call(&router, Method::GET, &path, None, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["recorded"], json!(false));
    assert_eq!(body["reason"], json!("invalid_custom_data"));
    let unknown_key = signed_ssv(
        &signing,
        &SSVQuery {
            api_key: "appl_unknown",
            transaction_id: "txn-4",
            client_transaction_id: "ctx-4",
            ..query
        },
    );
    let (status, body) = call(&router, Method::GET, &unknown_key, None, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["reason"], json!("unknown_api_key"));

    // 10. A key outage is 503 so Google retries; a fresh state has no cache.
    let outage = FakeHttp::new();
    outage.raise(
        "https://www.gstatic.com/admob/reward/verifier-keys.json",
        500,
    );
    let router = fr_api::router_with_state(state(&url, now, &outage));
    let (status, body) = call(&router, Method::GET, &first, None, None).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
}

// ---- Test reward and the promotional entitlement -------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_reward_grants_currency_and_an_entitlement_once() {
    let (_database, url) = migrated("test reward").await;
    let client = connect_ready(&url).await;
    seed_auth(&client, &["proj_ads", "proj_ent"]).await;
    seed_reward_world(&client, "proj_ads", "virtual_currency", "gems").await;
    seed_reward_world(&client, "proj_ent", "entitlement", "").await;
    client
        .execute(
            "insert into api_keys (id, project_id, name, hash, prefix, permissions) \
             values ('key_ent', 'proj_ent', 'ent', $1, 'sk_ent_', $2)",
            &[
                &fr_db::models::sha256_hex("sk_ent_test"),
                &json!([
                    "project_configuration:integrations:read_write",
                    "customer_information:purchases:read_write"
                ]),
            ],
        )
        .await
        .expect("key");
    drop(client);

    let now = ts(NOW);
    let fake = FakeHttp::new();
    let router = fr_api::router_with_state(state(&url, now, &fake));
    let path = "/v2/projects/proj_ads/ads/reward_verifications/test";

    // 1. Bodies are strict, and the app must belong to the project.
    let (status, body) = call(
        &router,
        Method::POST,
        path,
        Some(ADMIN_KEY),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["param"], json!("app_user_id"));
    let (status, body) = call(
        &router,
        Method::POST,
        path,
        Some(ADMIN_KEY),
        Some(json!({ "app_user_id": "alice", "extra": 1 })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        body["message"],
        json!("Unrecognized key(s) in object: 'extra'")
    );
    let (status, body) = call(
        &router,
        Method::POST,
        path,
        Some(ADMIN_KEY),
        Some(json!({ "app_user_id": "alice", "app_id": "app_nope" })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["param"], json!("app_id"));

    // 2. A currency test reward: 201, the ledger row, the granted reward.
    let reward = json!({
        "app_user_id": "alice",
        "client_transaction_id": "test-ctx-1",
        "reward_amount": 10,
    });
    let (status, body) = call(
        &router,
        Method::POST,
        path,
        Some(ADMIN_KEY),
        Some(reward.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["object"], json!("ad_reward_verification"));
    assert_eq!(body["network"], json!("test"));
    assert_eq!(
        body["network_transaction_id"],
        json!("test_proj_ads_test-ctx-1")
    );
    assert_eq!(body["status"], json!("verified"));
    assert_eq!(body["is_sandbox"], json!(true));
    assert_eq!(body["reward_amount"], json!(10));
    assert_eq!(
        body["rewards"],
        json!([{ "type": "virtual_currency", "code": "gems", "amount": 5 }])
    );
    let (_, ledger) = call(
        &router,
        Method::GET,
        "/v2/projects/proj_ads/ads/reward_verifications?status=verified",
        Some(ADMIN_KEY),
        None,
    )
    .await;
    assert_eq!(ledger["items"].as_array().expect("items").len(), 1);

    // 3. The same client transaction id is recorded once.
    let (status, again) = call(&router, Method::POST, path, Some(ADMIN_KEY), Some(reward)).await;
    assert_eq!(status, StatusCode::CREATED, "{again}");
    assert_eq!(again["id"], body["id"]);
    let client = connect_ready(&url).await;
    let ledgers: i32 = client
        .query_one(
            "select count(*)::int as n from virtual_currency_transactions where project_id = 'proj_ads'",
            &[],
        )
        .await
        .expect("ledgers")
        .get("n");
    assert_eq!(ledgers, 1);
    let balance: i32 = client
        .query_one(
            "select balance from virtual_currency_balances b join customers c on c.id = b.customer_id \
             where c.project_id = 'proj_ads' and c.original_app_user_id = 'alice'",
            &[],
        )
        .await
        .expect("balance")
        .get("balance");
    assert_eq!(balance, 5);
    drop(client);

    // 4. An entitlement reward writes the promotional chain, and customer info grants it.
    let path = "/v2/projects/proj_ent/ads/reward_verifications/test";
    let (status, body) = call(
        &router,
        Method::POST,
        path,
        Some("sk_ent_test"),
        Some(json!({ "app_user_id": "bob", "client_transaction_id": "test-ctx-2" })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["status"], json!("verified"));
    assert_eq!(
        body["rewards"],
        json!([{
            "type": "entitlement",
            "identifier": "pro",
            "expires_at": "2026-09-01T13:00:00Z",
        }])
    );
    let client = connect_ready(&url).await;
    let subscription = client
        .query_one(
            "select store, store_key, product_identifier, period_type, entitlement_identifier, \
             purchase_date, expires_date, is_sandbox from subscriptions where project_id = 'proj_ent'",
            &[],
        )
        .await
        .expect("subscription");
    assert_eq!(subscription.get::<_, String>("store"), "promotional");
    assert_eq!(
        subscription.get::<_, String>("product_identifier"),
        "rc_promo_pro_ad_reward"
    );
    assert_eq!(subscription.get::<_, String>("period_type"), "promotional");
    assert_eq!(
        subscription.get::<_, Option<String>>("entitlement_identifier"),
        Some("pro".to_owned())
    );
    assert_eq!(
        subscription.get::<_, DateTime<Utc>>("expires_date"),
        ts("2026-09-01T13:00:00Z")
    );
    assert!(
        subscription
            .get::<_, String>("store_key")
            .starts_with("adr_adrw_")
    );
    assert!(subscription.get::<_, bool>("is_sandbox"));
    drop(client);
    let (status, body) = call(
        &router,
        Method::GET,
        "/v1/subscribers/bob",
        Some("appl_ads_1"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["subscriber"]["entitlements"]["pro"]["product_identifier"],
        json!("rc_promo_pro_ad_reward")
    );
    assert_eq!(
        body["subscriber"]["entitlements"]["pro"]["expires_date"],
        json!("2026-09-01T13:00:00Z")
    );
}

// ---- Apple Search Ads -----------------------------------------------------------------------

fn apple_private_key_pem() -> String {
    let key = p256::SecretKey::from_slice(&[9u8; 32]).expect("key");
    key.to_sec1_pem(p256::pkcs8::LineEnding::LF)
        .expect("pem")
        .to_string()
}

async fn seed_apple(client: &Client, project: &str, private_key: &str, now: DateTime<Utc>) {
    let key = fr_secrets::secret_key_from(Some(SECRET_KEY), None)
        .expect("key")
        .expect("key");
    let mut update: std::collections::BTreeMap<String, fr_secrets::SecretUpdate> =
        std::collections::BTreeMap::new();
    update.insert(
        "private_key".to_owned(),
        fr_secrets::SecretUpdate::Set(private_key.to_owned()),
    );
    let merged = fr_secrets::merge_secrets(None, &update, Some(&key)).expect("seal");
    client
        .execute(
            "insert into integrations (id, project_id, kind, name, enabled, environment, settings, \
             secrets, secret_hints, created_at) values ($1, $2, 'apple_search_ads', 'Apple Search Ads', \
             true, 'both', $3, $4, $5, $6)",
            &[
                &format!("intg_apple_{project}"),
                &project,
                &json!({
                    "org_id": "org-1",
                    "client_id": "adv-client",
                    "team_id": "team-1",
                    "key_id": "key-1",
                }),
                &merged.sealed,
                &json!({ "private_key": "••••" }),
                &now,
            ],
        )
        .await
        .expect("apple integration");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn apple_search_ads_syncs_names_and_records_failures() {
    let (_database, url) = migrated("apple sync").await;
    let client = connect_ready(&url).await;
    seed_auth(&client, &["proj_ads", "proj_apple"]).await;
    seed_apple(&client, "proj_ads", &apple_private_key_pem(), ts(NOW)).await;
    client
        .execute(
            "insert into api_keys (id, project_id, name, hash, prefix, permissions) \
             values ('key_apple', 'proj_apple', 'apple', $1, 'sk_app_', $2)",
            &[&fr_db::models::sha256_hex("sk_apple_test"), &json!(["*"])],
        )
        .await
        .expect("key");
    // A customer attributed to campaign 1 and ad group 10 before the names were loaded.
    client
        .execute(
            "insert into customers (id, project_id, original_app_user_id, first_seen, last_seen) \
             values ('cus_apple', 'proj_ads', 'cus_apple', $1, $1)",
            &[&ts(NOW)],
        )
        .await
        .expect("customer");
    client
        .execute(
            "insert into customer_attribution (customer_id, project_id, media_source, campaign_id, ad_group_id) \
             values ('cus_apple', 'proj_ads', 'Apple Search Ads', '1', '10')",
            &[],
        )
        .await
        .expect("attribution");
    drop(client);

    let now = ts(NOW);
    let fake = FakeHttp::new();
    fake.on(
        "https://appleid.apple.com/auth/oauth2/token",
        200,
        json!({ "access_token": "apple-token" }),
    );
    fake.on(
        "https://api.searchads.apple.com/api/v5/campaigns?",
        200,
        json!({ "data": [
            { "id": 1, "name": "Launch" },
            { "id": 2, "name": "Scale" },
        ]}),
    );
    fake.on(
        "https://api.searchads.apple.com/api/v5/campaigns/1/adgroups?",
        200,
        json!({ "data": [{ "id": 10, "name": "Prospecting" }] }),
    );
    fake.on(
        "https://api.searchads.apple.com/api/v5/campaigns/2/adgroups?",
        200,
        json!({ "data": [{ "id": 20, "name": "Retargeting" }] }),
    );
    let router = fr_api::router_with_state(state(&url, now, &fake));
    let path = "/v2/projects/proj_ads/ads/apple_search_ads/sync";
    let (status, body) = call(&router, Method::POST, path, Some(ADMIN_KEY), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({ "object": "apple_search_ads_sync", "campaigns": 2 })
    );

    // The client secret is an ES256 JWT signed with the API user's key.
    let token_request = fake
        .requests()
        .into_iter()
        .find(|request| {
            request
                .url
                .starts_with("https://appleid.apple.com/auth/oauth2/token")
        })
        .expect("token request");
    assert!(
        token_request.url.contains("grant_type=client_credentials"),
        "{}",
        token_request.url
    );
    assert!(
        token_request.url.contains("scope=searchadsorg"),
        "{}",
        token_request.url
    );
    let secret = token_request
        .url
        .split("client_secret=")
        .nth(1)
        .and_then(|rest| rest.split('&').next())
        .expect("client secret");
    let parts: Vec<&str> = secret.split('.').collect();
    assert_eq!(parts.len(), 3);
    let decode = |part: &str| {
        let mut padded = part.replace('-', "+").replace('_', "/");
        while !padded.len().is_multiple_of(4) {
            padded.push('=');
        }
        STANDARD.decode(padded).expect("base64")
    };
    assert_eq!(
        String::from_utf8(decode(parts[0])).expect("header"),
        json!({ "alg": "ES256", "kid": "key-1" }).to_string()
    );
    let claims: Value = serde_json::from_slice(&decode(parts[1])).expect("claims");
    assert_eq!(decode(parts[2]).len(), 64, "ES256 is r‖s");
    assert_eq!(claims["sub"], json!("adv-client"));
    assert_eq!(claims["aud"], json!("https://appleid.apple.com"));
    assert_eq!(claims["iss"], json!("team-1"));
    assert_eq!(claims["iat"], json!(NOW_MS / 1000));
    assert_eq!(claims["exp"], json!(NOW_MS / 1000 + 3600));

    let client = connect_ready(&url).await;
    let settings: Value = client
        .query_one(
            "select settings, last_error, consecutive_failures from integrations where id = 'intg_apple_proj_ads'",
            &[],
        )
        .await
        .expect("integration")
        .get("settings");
    assert_eq!(settings["names"]["campaigns"]["1"], json!("Launch"));
    assert_eq!(settings["names"]["campaigns"]["2"], json!("Scale"));
    assert_eq!(settings["names"]["ad_groups"]["10"], json!("Prospecting"));
    assert_eq!(settings["names"]["ad_groups"]["20"], json!("Retargeting"));
    assert_eq!(settings["last_sync_at"], json!(NOW_MS));
    assert_eq!(settings["last_sync_error"], Value::Null);
    let attribution = client
        .query_one(
            "select campaign, ad_group from customer_attribution where customer_id = 'cus_apple'",
            &[],
        )
        .await
        .expect("attribution");
    assert_eq!(
        attribution.get::<_, Option<String>>("campaign"),
        Some("Launch".to_owned())
    );
    assert_eq!(
        attribution.get::<_, Option<String>>("ad_group"),
        Some("Prospecting".to_owned())
    );
    // The report names the campaign too.
    let (status, report) = call(
        &router,
        Method::GET,
        "/v2/projects/proj_ads/ads/apple_search_ads/report?range=90d",
        Some(ADMIN_KEY),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{report}");
    assert_eq!(report["names_loaded"], json!(2));
    drop(client);

    // A project without an Apple Search Ads connection is 422.
    let (status, body) = call(
        &router,
        Method::POST,
        "/v2/projects/proj_apple/ads/apple_search_ads/sync",
        Some("sk_apple_test"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(
        body["message"],
        json!("Apple Search Ads is not set up for this project.")
    );
    // A read key cannot sync.
    let (status, _) = call(&router, Method::POST, path, Some(READ_KEY), None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // Apple's failure is recorded on the connection and answered 422.
    fake.raise("https://appleid.apple.com/auth/oauth2/token", 500);
    let (status, body) = call(&router, Method::POST, path, Some(ADMIN_KEY), None).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["message"], json!("Apple answered HTTP 500."));
    let client = connect_ready(&url).await;
    let row = client
        .query_one(
            "select settings, last_error, consecutive_failures from integrations where id = 'intg_apple_proj_ads'",
            &[],
        )
        .await
        .expect("integration");
    let settings: Value = row.get("settings");
    assert_eq!(
        settings["last_sync_error"],
        json!("Apple answered HTTP 500.")
    );
    assert_eq!(
        row.get::<_, Option<String>>("last_error"),
        Some("Apple answered HTTP 500.".to_owned())
    );
    // The names loaded before the failure are still there.
    assert_eq!(settings["names"]["campaigns"]["1"], json!("Launch"));
}

// ---- The benchmark job ----------------------------------------------------------------------

async fn seed_benchmark_project(
    client: &Client,
    id: &str,
    category: &str,
    values: Option<Value>,
    day: &str,
) {
    client
        .execute(
            "insert into projects (id, name, benchmarks_share, benchmarks_category) \
             values ($1, $2, true, $3)",
            &[&id, &id, &category],
        )
        .await
        .expect("benchmark project");
    if let Some(metrics) = values {
        client
            .execute(
                "insert into benchmark_project_values \
                 (project_id, platform, country, category, metrics, computed_on, computed_at) \
                 values ($1, 'all', 'all', $2, $3, $4, $5)",
                &[&id, &category, &metrics, &day, &ts(NOW)],
            )
            .await
            .expect("benchmark values");
    }
}

fn peer_metrics(churn: f64) -> Value {
    json!({ "churn": { "value": churn, "sample": 100 } })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn benchmark_job_steps_one_project_then_publishes_k_anonymous_groups() {
    let (_database, url) = migrated("benchmark job").await;
    let client = connect_ready(&url).await;
    seed_auth(&client, &["proj_ads"]).await;
    // Five peers in "gaming" with today's values (a published group rounds down to 5), two
    // projects the job still has to compute, and one lonely project k-anonymity hides.
    for (id, churn) in [
        ("p_one", 2.0),
        ("p_two", 4.0),
        ("p_three", 6.0),
        ("p_four", 8.0),
        ("p_five", 10.0),
    ] {
        seed_benchmark_project(
            &client,
            id,
            "gaming",
            Some(peer_metrics(churn)),
            "2026-09-01",
        )
        .await;
    }
    seed_benchmark_project(&client, "p_due_one", "gaming", None, "2026-09-01").await;
    seed_benchmark_project(&client, "p_due_two", "gaming", None, "2026-09-01").await;
    seed_benchmark_project(
        &client,
        "p_lonely",
        "education",
        Some(peer_metrics(9.0)),
        "2026-09-01",
    )
    .await;
    drop(client);

    let now = ts(NOW);
    let fake = FakeHttp::new();
    let options = JobOptions {
        enabled: true,
        force: true,
        max_projects: Some(1),
        benchmark: Some(fr_charts::benchmarks::BenchmarkOptions {
            k: Some(2),
            k_deciles: Some(2),
            min_sample: HashMap::new(),
        }),
    };

    // 1. Off, and before 02:00 UTC, the job does nothing.
    let client = connect_ready(&url).await;
    let mut off_client = client;
    let off = JobOptions {
        enabled: false,
        ..options.clone()
    };
    assert_eq!(
        run_benchmark_job(&mut off_client, now, &off)
            .await
            .expect("off"),
        BenchmarkJobReport::default()
    );
    let early = ts("2026-09-01T01:00:00Z");
    let early_options = JobOptions {
        force: false,
        ..options.clone()
    };
    assert_eq!(
        run_benchmark_job(&mut off_client, early, &early_options)
            .await
            .expect("early"),
        BenchmarkJobReport::default()
    );

    // 2. One step computes one project; the next finishes the night and aggregates.
    let first = run_benchmark_job(&mut off_client, now, &options)
        .await
        .expect("first");
    assert_eq!(first.computed, 1);
    assert!(!first.aggregated);
    let second = run_benchmark_job(&mut off_client, now, &options)
        .await
        .expect("second");
    assert_eq!(second.computed, 1);
    assert!(second.aggregated, "{second:?}");
    assert!(second.groups > 0, "{second:?}");

    // 3. The published groups carry the peers' percentiles, k-anonymised, and only for gaming.
    let rows = off_client
        .query(
            "select category, metric, projects, p10, p50, p90 from benchmark_aggregates \
             order by category, metric",
            &[],
        )
        .await
        .expect("aggregates");
    assert!(!rows.is_empty());
    for row in &rows {
        // Only the gaming peers and the "all categories" group publish; education has one project.
        assert!(
            matches!(row.get::<_, String>("category").as_str(), "gaming" | "all"),
            "{:?}",
            row.get::<_, String>("category")
        );
        assert_eq!(row.get::<_, String>("metric"), "churn");
        // Five peer values round down to a multiple of five.
        assert_eq!(row.get::<_, i32>("projects"), 5);
    }
    let churn = rows
        .iter()
        .find(|row| {
            row.get::<_, String>("category") == "gaming"
                && row.get::<_, String>("metric") == "churn"
        })
        .expect("churn row");
    assert_eq!(churn.get::<_, f64>("p50"), 6.0);
    assert_eq!(churn.get::<_, Option<f64>>("p10"), Some(2.8));
    assert_eq!(churn.get::<_, Option<f64>>("p90"), Some(9.2));
    assert!(
        !rows
            .iter()
            .any(|row| row.get::<_, String>("category") == "education"),
        "one project is under k and publishes nothing"
    );
    let run = off_client
        .query_one(
            "select aggregated_at, groups, projects from benchmark_runs where day = '2026-09-01'",
            &[],
        )
        .await
        .expect("run");
    assert!(
        run.get::<_, Option<DateTime<Utc>>>("aggregated_at")
            .is_some()
    );
    assert!(run.get::<_, i32>("groups") > 0);
    assert_eq!(run.get::<_, i32>("projects"), 8);
    // Every sharing project kept values (the two computed ones from the chart engine, empty here).
    let values: i32 = off_client
        .query_one(
            "select count(distinct project_id)::int as n from benchmark_project_values",
            &[],
        )
        .await
        .expect("values")
        .get("n");
    assert_eq!(values, 8);
    drop(off_client);

    // 4. The scheduler's entry opens its own connection and runs one step.
    let report = run_benchmark_tick(Some(&url), now, &options)
        .await
        .expect("tick");
    assert_eq!(report.computed, 0);
    let report = run_benchmark_tick(None, now, &options).await;
    assert!(report.is_err());

    // 5. The route shows the freshly published peer group (the key is bound to its project).
    let client = connect_ready(&url).await;
    client
        .execute(
            "insert into api_keys (id, project_id, name, hash, prefix, permissions) \
             values ('key_peer', 'p_one', 'peer', $1, 'sk_peer_', $2)",
            &[
                &fr_db::models::sha256_hex("sk_peer_test"),
                &json!([
                    "charts_metrics:charts:read",
                    "project_configuration:projects:read"
                ]),
            ],
        )
        .await
        .expect("key");
    drop(client);
    let router = fr_api::router_with_state(
        state(&url, now, &fake)
            .with_benchmarks(true)
            .with_benchmark_options(Some(fr_charts::benchmarks::BenchmarkOptions {
                k: Some(2),
                k_deciles: Some(2),
                min_sample: HashMap::new(),
            })),
    );
    let (status, body) = call(
        &router,
        Method::GET,
        "/v2/projects/p_one/benchmarks?category=gaming",
        Some("sk_peer_test"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["available"], json!(true));
    assert_eq!(body["peer_group"]["projects"], json!(5));
}
