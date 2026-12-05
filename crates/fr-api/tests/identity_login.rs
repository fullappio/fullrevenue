//! App sign-in against a real database and a fake Firebase/OpenID Connect identity provider:
//! `POST /v1/auth/login`, then `POST /v1/auth/token` with the refresh token it issued.
//!
//! It opens a temp SQLite file with the generated schema, seeds four projects (Auth on/off,
//! anonymous on/off, no enabled provider), their apps and Firebase/OIDC providers, and calls the
//! axum router with `tower::ServiceExt::oneshot` exactly like the Worker/self-host adapters. The
//! provider's JWKS endpoints are a recorded table behind [`fr_api::SsoTransport`]: no test touches
//! the network.
//!
//! Ported from `apps/server/src/routes/identity.ts` (`login`) and
//! `apps/server/src/services/identity/sessions.ts` (`signIn`). What it proves:
//! - an anonymous sign-in mints `$RCAnonymousID:` + 32 hex, creates the customer, the session row
//!   (refresh hash, 30 days) and the access token's row, and cleans up sessions stale for a day;
//! - a Firebase ID token verifies against the published keys, maps the claim to an app user id and
//!   writes the identity link; a second sign-in advances `logins`/`last_login_at` and duplicates
//!   nothing; an OIDC token picks its provider by `iss`;
//! - `link_to_id` runs the SDK's `logIn` merge: the anonymous customer is merged and its alias row
//!   follows;
//! - every refusal: Auth off, anonymous off, an unsupported method, a missing `id_token`, a bad
//!   signature, a wrong issuer, a provider kind with no enabled provider, a missing method and a
//!   non-public key;
//! - the headers the SDK needs: `X-RevenueCat-Request-Time`, `cache-control: no-store`, CORS;
//! - `/auth/token` rotates the refresh token the login issued, with the same access token shape.
//!
//! Fixed clock: `2026-09-01T12:00:00Z`; the second sign-in runs an hour later.

use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::{DateTime, Utc};
use http::{HeaderMap, Method, Request, StatusCode};
use rsa::pkcs1v15::SigningKey;
use rsa::signature::{SignatureEncoding, Signer};
use rsa::traits::PublicKeyParts;
use rsa::{RsaPrivateKey, RsaPublicKey};
use serde_json::{Value, json};
use sha2::Sha256;
use tower::ServiceExt;

use fr_api::AppState;
use fr_db::Client;
use fr_db::Executor;

use fr_test_support::{TestDb as TestDatabase, connect_ready};

/// The fixed request time: `2026-09-01T12:00:00.000Z`.
const NOW: &str = "2026-09-01T12:00:00Z";
const SIGNING_KEY: &str = "BwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwc=";

/// The provider seed: Postgres builds the one-element `text[]` from the bound audience; SQLite
/// stores the same array as JSON text, so the parameter already holds `["…"]`.
const AUTH_PROVIDER_INSERT: &str = "insert into auth_providers (id, project_id, kind, name, \
     issuer, audiences, jwks_url, firebase_project_id, app_user_id_claim, app_user_id_prefix, \
     enabled, created_at, updated_at) values ($1, $2, $3, $1, $4, $5, $6, $7, $8, $9, $10, $11, $11)";
const HOST: &str = "api.fullrevenue.test";
const ORIGIN: &str = "https://api.fullrevenue.test";
const FIREBASE_JWKS: &str =
    "https://www.googleapis.com/service_accounts/v1/jwk/securetoken@system.gserviceaccount.com";
const OIDC_JWKS: &str = "https://issuer.example/.well-known/jwks.json";
const FIREBASE_ISSUER: &str = "https://securetoken.google.com/fbproj";
const OIDC_ISSUER: &str = "https://issuer.example";
const PUBLIC_KEY: &str = "rc_public_login";
/// A subscriber token is never a public SDK key.
const SUBSCRIBER_LOOKALIKE: &str = "eyJhbGciOiJFZERTQSJ9.eyJzdWIiOiJ4In0.c2ln";
const ANON_ID: &str = "$RCAnonymousID:0123456789abcdef0123456789abcdef";

fn ts(value: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(value)
        .unwrap_or_else(|error| panic!("{value}: {error}"))
        .with_timezone(&Utc)
}

fn base64url(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

/// A compact RS256 JWT with the provider's published `kid`.
fn sign_jwt(key: &RsaPrivateKey, kid: &str, claims: &Value) -> String {
    let header = base64url(
        serde_json::to_vec(&json!({ "alg": "RS256", "kid": kid, "typ": "JWT" }))
            .expect("header")
            .as_slice(),
    );
    let payload = base64url(serde_json::to_vec(claims).expect("claims").as_slice());
    let signature =
        SigningKey::<Sha256>::new(key.clone()).sign(format!("{header}.{payload}").as_bytes());
    format!("{header}.{payload}.{}", base64url(&signature.to_bytes()))
}

fn jwk(key: &RsaPrivateKey, kid: &str) -> Value {
    let public = RsaPublicKey::from(key);
    json!({
        "kty": "RSA",
        "kid": kid,
        "alg": "RS256",
        "use": "sig",
        "n": base64url(&public.n().to_bytes_be()),
        "e": base64url(&public.e().to_bytes_be()),
    })
}

/// The fake identity provider's JWKS endpoints: Google's for Firebase and the OIDC provider's.
#[derive(Clone)]
struct FakeIdp {
    firebase: String,
    oidc: String,
}

impl fr_api::SsoTransport for FakeIdp {
    fn send<'a>(&'a self, request: fr_api::SsoHttpRequest) -> fr_api::SsoFuture<'a> {
        let firebase = self.firebase.clone();
        let oidc = self.oidc.clone();
        Box::pin(async move {
            let body = if request.url == FIREBASE_JWKS {
                firebase
            } else if request.url == OIDC_JWKS {
                oidc
            } else {
                return Err(format!(
                    "unexpected request to the fake identity provider: {}",
                    request.url
                ));
            };
            Ok(fr_api::SsoHttpResponse::new(200, body))
        })
    }
}

fn router_at(url: &str, now: DateTime<Utc>, idp: &FakeIdp) -> Router {
    fr_api::router_with_state(
        AppState::with_clock(url, now)
            .with_signing_key(SIGNING_KEY)
            .expect("the test signing key")
            .with_sso_transport(Arc::new(idp.clone())),
    )
}

// ---- Seeding ------------------------------------------------------------------------------------

async fn seed(client: &Client) {
    let now = ts(NOW);
    client
        .execute(
            "insert into projects (id, name, auth_settings, created_at) values \
             ('proj_auth', 'Auth on', '{\"enabled\":true,\"allow_anonymous\":true}', $1), \
             ('proj_off', 'Auth off', '{\"enabled\":false,\"allow_anonymous\":true}', $1), \
             ('proj_noanon', 'Anon off', '{\"enabled\":true,\"allow_anonymous\":false}', $1), \
             ('proj_noprov', 'No provider', '{\"enabled\":true,\"allow_anonymous\":true}', $1)",
            &[&now],
        )
        .await
        .expect("insert projects");
    for (app, project, key) in [
        ("app_auth", "proj_auth", PUBLIC_KEY),
        ("app_off", "proj_off", "rc_public_off"),
        ("app_noanon", "proj_noanon", "rc_public_noanon"),
        ("app_noprov", "proj_noprov", "rc_public_noprov"),
    ] {
        client
            .execute(
                "insert into apps (id, project_id, name, type, public_key, created_at) \
                 values ($1, $2, $3, 'ios', $4, $5)",
                &[&app, &project, &app, &key, &now],
            )
            .await
            .expect("insert app");
    }
    for (id, project, kind, issuer, audience, jwks, claim, prefix, enabled, created) in [
        (
            "idp_fb",
            "proj_auth",
            "firebase",
            FIREBASE_ISSUER,
            "fbproj",
            Option::<&str>::None,
            "user_id",
            "fb_",
            true,
            "2026-08-01T08:00:00Z",
        ),
        (
            "idp_oidc",
            "proj_auth",
            "oidc",
            OIDC_ISSUER,
            "client-1",
            Some(OIDC_JWKS),
            "email",
            "",
            true,
            "2026-08-01T09:00:00Z",
        ),
        (
            "idp_off",
            "proj_noprov",
            "firebase",
            FIREBASE_ISSUER,
            "fbproj",
            Option::<&str>::None,
            "user_id",
            "fb_",
            false,
            "2026-08-01T08:00:00Z",
        ),
    ] {
        // SQLite stores the `text[]` column as JSON text, so the one audience binds as `["…"]`.
        let audiences = serde_json::json!([audience]).to_string();
        client
            .execute(
                AUTH_PROVIDER_INSERT,
                &[
                    &id,
                    &project,
                    &kind,
                    &issuer,
                    &audiences,
                    &jwks,
                    &(kind == "firebase").then_some("fbproj"),
                    &claim,
                    &prefix,
                    &enabled,
                    &ts(created),
                ],
            )
            .await
            .expect("insert provider");
    }

    // The anonymous customer a `link_to_id` merge moves into a named customer.
    client
        .execute(
            "insert into customers (id, project_id, original_app_user_id, first_seen, last_seen) \
             values ('cus_merge', 'proj_auth', $1, $2, $2)",
            &[&ANON_ID, &now],
        )
        .await
        .expect("insert anonymous customer");
    client
        .execute(
            "insert into customer_aliases (project_id, app_user_id, customer_id, created_at) \
             values ('proj_auth', $1, 'cus_merge', $2)",
            &[&ANON_ID, &now],
        )
        .await
        .expect("insert alias");

    // One session expired two days ago (dropped by the login's cleanup) and one twelve hours ago
    // (kept a day after expiry for "revoked" answers).
    for (id, hash, expires) in [
        ("ses_stale", "stale-hash", "2026-08-30T12:00:00Z"),
        ("ses_keep", "keep-hash", "2026-09-01T00:00:00Z"),
    ] {
        client
            .execute(
                "insert into identity_sessions (id, project_id, app_id, app_user_id, method, \
                 refresh_hash, expires_at, created_at, last_used_at) values \
                 ($1, 'proj_auth', 'app_auth', 'old-user', 'anonymous', $2, $3, $4, $4)",
                &[&id, &hash, &ts(expires), &now],
            )
            .await
            .unwrap_or_else(|error| panic!("insert session {id}: {error}"));
    }
}

// ---- HTTP helpers -------------------------------------------------------------------------------

/// Calls the router once with the SDK's headers; `body` must be JSON text.
async fn call(
    router: &Router,
    method: Method,
    uri: &str,
    headers: &[(&str, &str)],
    body: Option<&str>,
) -> (StatusCode, HeaderMap, Value) {
    let mut request = Request::builder().method(method).uri(uri);
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    let request = request
        .body(body.map_or_else(Body::empty, |body| Body::from(body.to_owned())))
        .unwrap();
    let response = router.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
        .await
        .unwrap();
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).into_owned()))
    };
    (status, headers, body)
}

async fn login(router: &Router, key: &str, body: &Value) -> (StatusCode, HeaderMap, Value) {
    call(
        router,
        Method::POST,
        "/v1/auth/login",
        &[
            ("host", HOST),
            ("x-forwarded-proto", "https"),
            ("content-type", "application/json"),
            ("authorization", &format!("Bearer {key}")),
        ],
        Some(&body.to_string()),
    )
    .await
}

fn payload(token: &str) -> Value {
    let part = token.split('.').nth(1).expect("a JWT payload");
    serde_json::from_slice(&URL_SAFE_NO_PAD.decode(part).expect("base64url")).expect("JSON")
}

fn token_header(token: &str, index: usize) -> Value {
    let part = token.split('.').nth(index).expect("a JWT part");
    serde_json::from_slice(&URL_SAFE_NO_PAD.decode(part).expect("base64url")).expect("JSON")
}

fn assert_sdk_response(headers: &HeaderMap) {
    assert_eq!(
        headers.get("x-revenuecat-request-time").unwrap(),
        ts(NOW).timestamp_millis().to_string().as_str()
    );
    assert_eq!(headers.get("cache-control").unwrap(), "no-store");
    assert_eq!(headers.get("pragma").unwrap(), "no-cache");
    assert_eq!(headers.get("access-control-allow-origin").unwrap(), "*");
    assert_eq!(
        headers.get("access-control-allow-methods").unwrap(),
        "POST, OPTIONS"
    );
}

async fn scalar(client: &Client, sql: &str, param: Option<&str>) -> i64 {
    let row = match param {
        Some(param) => client.query_one(sql, &[&param]).await,
        None => client.query_one(sql, &[]).await,
    }
    .unwrap_or_else(|error| panic!("{sql}: {error}"));
    row.get::<_, i64>("n")
}

// ---- The test -----------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn app_sign_in_matches_the_typescript() {
    let database = TestDatabase::start("").await;
    let url = database.url();

    let client = connect_ready(&url).await;
    seed(&client).await;

    // The providers' published keys: one for Firebase, one for OIDC. A third, unpublished key signs
    // the bad-signature token.
    let mut rng = rand::thread_rng();
    let firebase_key = RsaPrivateKey::new(&mut rng, 2048).expect("Firebase RSA key");
    let oidc_key = RsaPrivateKey::new(&mut rng, 2048).expect("OIDC RSA key");
    let other_key = RsaPrivateKey::new(&mut rng, 2048).expect("unpublished RSA key");
    let idp = FakeIdp {
        firebase: json!({ "keys": [jwk(&firebase_key, "fb")] }).to_string(),
        oidc: json!({ "keys": [jwk(&oidc_key, "oidc")] }).to_string(),
    };

    let now = ts(NOW);
    let router = router_at(&url, now, &idp);

    // ---- 1. The preflight Hono answers for `/auth/*` ------------------------------------------
    let (status, headers, _) = call(
        &router,
        Method::OPTIONS,
        "/auth/login",
        &[
            (
                "access-control-request-headers",
                "authorization, content-type",
            ),
            ("access-control-request-method", "POST"),
        ],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(headers.get("access-control-allow-origin").unwrap(), "*");
    assert_eq!(
        headers.get("access-control-allow-headers").unwrap(),
        "authorization, content-type, x-platform, x-version, x-is-sandbox"
    );
    assert_eq!(
        headers.get("access-control-allow-methods").unwrap(),
        "POST, OPTIONS"
    );
    // A preflight without `authorization` is Hono's 404.
    let (status, _, _) = call(
        &router,
        Method::OPTIONS,
        "/auth/login",
        &[("access-control-request-headers", "content-type")],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // ---- 2. Anonymous sign-in: customer, session, access token row, tokens ---------------------
    let (status, headers, body) =
        login(&router, PUBLIC_KEY, &json!({ "method": "anonymous" })).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_sdk_response(&headers);
    assert_eq!(body.as_object().unwrap().len(), 6, "{body}");
    let anonymous_refresh = body["refresh_token"]
        .as_str()
        .expect("refresh token")
        .to_owned();
    let anonymous_access = body["access_token"]
        .as_str()
        .expect("access token")
        .to_owned();
    assert!(anonymous_access.starts_with("eyJ"), "{body}");
    assert_eq!(body["id_token"].as_str().unwrap().split('.').count(), 3);
    assert_eq!(body["scope"], json!("openid offline_access"));
    assert_eq!(body["expires_in"], json!(3600));
    assert_eq!(body["token_type"], json!("Bearer"));
    assert!(anonymous_refresh.starts_with("frrf_"));
    assert_eq!(anonymous_refresh.len(), "frrf_".len() + 64);

    let claims = payload(&anonymous_access);
    let anonymous_id = claims["rc.app_user_id"]
        .as_str()
        .expect("rc.app_user_id")
        .to_owned();
    assert!(
        anonymous_id.starts_with("$RCAnonymousID:"),
        "{anonymous_id}"
    );
    assert_eq!(anonymous_id.len(), "$RCAnonymousID:".len() + 32);
    assert_eq!(claims["sub"], json!(anonymous_id));
    assert_eq!(claims["aud"], json!("app_auth"));
    assert_eq!(claims["iss"], json!(ORIGIN));
    assert_eq!(claims["amr"], json!(["anonymous"]));
    assert_eq!(claims["scope"], json!("openid offline_access"));
    assert_eq!(claims["iat"], json!(now.timestamp()));
    assert_eq!(claims["exp"], json!(now.timestamp() + 3600));
    assert_eq!(claims["client_id"], json!("app_auth"));
    assert!(claims["jti"].as_str().is_some_and(|jti| !jti.is_empty()));
    let id_claims = payload(body["id_token"].as_str().unwrap());
    assert_eq!(
        token_header(body["id_token"].as_str().unwrap(), 0)["typ"],
        json!("JWT")
    );
    assert_eq!(id_claims["auth_time"], json!(now.timestamp()));
    assert_eq!(id_claims["sub"], json!(anonymous_id));
    assert!(id_claims.get("idp").is_none());

    assert_eq!(
        scalar(
            &client,
            "select count(*) as n from customers where project_id = 'proj_auth' \
             and original_app_user_id = $1",
            Some(anonymous_id.as_str())
        )
        .await,
        1
    );
    assert_eq!(
        scalar(
            &client,
            "select count(*) as n from customer_aliases where project_id = 'proj_auth' \
             and app_user_id = $1",
            Some(anonymous_id.as_str())
        )
        .await,
        1
    );
    assert_eq!(
        scalar(
            &client,
            "select count(*) as n from identity_sessions where project_id = 'proj_auth' \
             and app_user_id = $1 and method = 'anonymous' and provider_id is null \
             and subject is null",
            Some(anonymous_id.as_str())
        )
        .await,
        1,
        "the sign-in has a session with no provider"
    );
    let session = client
        .query_one(
            "select refresh_hash, expires_at, last_used_at from identity_sessions \
             where app_user_id = $1",
            &[&anonymous_id],
        )
        .await
        .expect("the anonymous session");
    assert_eq!(
        session.get::<_, String>("refresh_hash"),
        fr_db::models::sha256_hex(&anonymous_refresh),
        "the refresh token is stored only as its hash"
    );
    assert_eq!(
        session.get::<_, DateTime<Utc>>("expires_at"),
        now + chrono::Duration::days(30)
    );
    assert_eq!(session.get::<_, DateTime<Utc>>("last_used_at"), now);
    assert_eq!(
        scalar(
            &client,
            "select count(*) as n from subscriber_tokens t join identity_sessions s \
             on s.id = t.session_id where s.app_user_id = $1 and t.app_id = 'app_auth'",
            Some(anonymous_id.as_str())
        )
        .await,
        1,
        "the access token is stored beside its session"
    );
    let access_row = client
        .query_one(
            "select t.expires_at from subscriber_tokens t join identity_sessions s \
             on s.id = t.session_id where s.app_user_id = $1",
            &[&anonymous_id],
        )
        .await
        .expect("the access token row");
    assert_eq!(
        access_row.get::<_, DateTime<Utc>>("expires_at"),
        now + chrono::Duration::hours(1)
    );
    // Stale cleanup: expired for two days goes, expired for twelve hours stays.
    assert_eq!(
        scalar(
            &client,
            "select count(*) as n from identity_sessions where id = 'ses_stale'",
            None
        )
        .await,
        0
    );
    assert_eq!(
        scalar(
            &client,
            "select count(*) as n from identity_sessions where id = 'ses_keep'",
            None
        )
        .await,
        1
    );

    // ---- 3. The bearer must be the app's public SDK key ---------------------------------------
    for key in ["sk_not_a_public_key", SUBSCRIBER_LOOKALIKE] {
        let (status, headers, body) = login(&router, key, &json!({ "method": "anonymous" })).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
        assert_eq!(
            body,
            json!({
                "code": 7225,
                "message": "Sign-in needs the app's public SDK key as the bearer token.",
            })
        );
        assert_sdk_response(&headers);
    }
    let (status, _, body) = call(
        &router,
        Method::POST,
        "/v1/auth/login",
        &[("host", HOST), ("content-type", "application/json")],
        Some(&json!({ "method": "anonymous" }).to_string()),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body["code"], json!(7225));

    // ---- 4. A Firebase ID token verifies and links --------------------------------------------
    let firebase_claims = |sub: &str, user: &str| {
        json!({
            "iss": FIREBASE_ISSUER,
            "aud": "fbproj",
            "sub": sub,
            "user_id": user,
            "iat": now.timestamp() - 60,
            "exp": now.timestamp() + 5400,
            "auth_time": now.timestamp() - 120,
        })
    };
    let firebase_token = sign_jwt(
        &firebase_key,
        "fb",
        &firebase_claims("firebase-uid-1", "user-1"),
    );
    let (status, headers, body) = login(
        &router,
        PUBLIC_KEY,
        &json!({ "method": "firebase", "id_token": firebase_token, "scope": "openid" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_sdk_response(&headers);
    let firebase_refresh = body["refresh_token"].as_str().expect("refresh").to_owned();
    let access = body["access_token"].as_str().expect("access");
    let claims = payload(access);
    assert_eq!(claims["rc.app_user_id"], json!("fb_user-1"));
    assert_eq!(claims["sub"], json!("fb_user-1"));
    assert_eq!(claims["amr"], json!(["firebase"]));
    assert_eq!(claims["scope"], json!("openid"));
    let id_claims = payload(body["id_token"].as_str().unwrap());
    assert_eq!(id_claims["idp"], json!("idp_fb"));
    let link = client
        .query_one(
            "select app_user_id, logins, last_login_at from identity_links \
             where provider_id = 'idp_fb' and subject = 'firebase-uid-1'",
            &[],
        )
        .await
        .expect("the Firebase link");
    assert_eq!(link.get::<_, String>("app_user_id"), "fb_user-1");
    assert_eq!(link.get::<_, i32>("logins"), 1);
    assert_eq!(link.get::<_, DateTime<Utc>>("last_login_at"), now);
    assert_eq!(
        scalar(
            &client,
            "select count(*) as n from customers where project_id = 'proj_auth' \
             and original_app_user_id = 'fb_user-1'",
            None
        )
        .await,
        1
    );
    assert_eq!(
        scalar(
            &client,
            "select count(*) as n from identity_sessions where project_id = 'proj_auth' \
             and app_user_id = 'fb_user-1' and method = 'firebase' \
             and provider_id = 'idp_fb' and subject = 'firebase-uid-1' \
             and refresh_hash = $1",
            Some(fr_db::models::sha256_hex(&firebase_refresh).as_str())
        )
        .await,
        1
    );

    // ---- 5. A second sign-in advances the link and duplicates nothing -------------------------
    let later = now + chrono::Duration::hours(1);
    let later_router = router_at(&url, later, &idp);
    let later_token = sign_jwt(
        &firebase_key,
        "fb",
        &json!({
            "iss": FIREBASE_ISSUER,
            "aud": "fbproj",
            "sub": "firebase-uid-1",
            "user_id": "user-1",
            "iat": later.timestamp() - 60,
            "exp": later.timestamp() + 3600,
            "auth_time": later.timestamp() - 60,
        }),
    );
    let (status, _, body) = login(
        &later_router,
        PUBLIC_KEY,
        &json!({ "method": "firebase", "id_token": later_token }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        payload(body["access_token"].as_str().unwrap())["rc.app_user_id"],
        json!("fb_user-1")
    );
    assert_eq!(
        scalar(
            &client,
            "select count(*) as n from identity_links where provider_id = 'idp_fb' \
             and subject = 'firebase-uid-1'",
            None
        )
        .await,
        1,
        "a second sign-in reuses the link"
    );
    assert_eq!(
        scalar(
            &client,
            "select logins::bigint as n from identity_links \
             where provider_id = 'idp_fb' and subject = 'firebase-uid-1'",
            None
        )
        .await,
        2
    );
    let row = client
        .query_one(
            "select last_login_at from identity_links \
             where provider_id = 'idp_fb' and subject = 'firebase-uid-1'",
            &[],
        )
        .await
        .expect("the link");
    assert_eq!(row.get::<_, DateTime<Utc>>("last_login_at"), later);
    assert_eq!(
        scalar(
            &client,
            "select count(*) as n from customers where project_id = 'proj_auth' \
             and original_app_user_id = 'fb_user-1'",
            None
        )
        .await,
        1
    );

    // ---- 6. `link_to_id` merges the anonymous customer and keeps its alias --------------------
    // The customer the anonymous sign-in made above merges into the named one.
    let anonymous_customer = client
        .query_one(
            "select id from customers where project_id = 'proj_auth' \
             and original_app_user_id = $1",
            &[&anonymous_id],
        )
        .await
        .expect("the anonymous customer")
        .get::<_, String>("id");
    let merge_router = router_at(&url, later, &idp);
    let (status, _, body) = login(
        &merge_router,
        PUBLIC_KEY,
        &json!({
            "method": "firebase",
            "id_token": later_token,
            "link_to_id": anonymous_id,
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        payload(body["access_token"].as_str().unwrap())["rc.app_user_id"],
        json!("fb_user-1")
    );
    let named_customer = client
        .query_one(
            "select id from customers where project_id = 'proj_auth' \
             and original_app_user_id = 'fb_user-1'",
            &[],
        )
        .await
        .expect("the named customer")
        .get::<_, String>("id");
    assert_eq!(
        scalar(
            &client,
            "select count(*) as n from customers where id = $1",
            Some(&anonymous_customer)
        )
        .await,
        0,
        "the anonymous customer is merged in, not left behind"
    );
    let alias_owner = client
        .query_one(
            "select customer_id from customer_aliases where project_id = 'proj_auth' \
             and app_user_id = $1",
            &[&anonymous_id],
        )
        .await
        .expect("the anonymous alias follows the merge")
        .get::<_, String>("customer_id");
    assert_eq!(alias_owner, named_customer);
    assert_eq!(
        scalar(
            &client,
            "select count(*) as n from identity_links where provider_id = 'idp_fb' \
             and subject = 'firebase-uid-1' and app_user_id = 'fb_user-1'",
            None
        )
        .await,
        1
    );

    // ---- 7. An OIDC token picks its provider by `iss` -----------------------------------------
    let oidc_token = sign_jwt(
        &oidc_key,
        "oidc",
        &json!({
            "iss": OIDC_ISSUER,
            "aud": "client-1",
            "sub": "oidc-sub-1",
            "email": "buyer@example.com",
            "iat": now.timestamp() - 60,
            "exp": now.timestamp() + 5400,
        }),
    );
    let (status, _, body) = login(
        &router,
        PUBLIC_KEY,
        &json!({ "method": "oidc", "id_token": oidc_token }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        payload(body["access_token"].as_str().unwrap())["rc.app_user_id"],
        json!("buyer@example.com")
    );
    assert_eq!(
        scalar(
            &client,
            "select count(*) as n from identity_links where provider_id = 'idp_oidc' \
             and subject = 'oidc-sub-1' and app_user_id = 'buyer@example.com'",
            None
        )
        .await,
        1
    );
    assert_eq!(
        payload(body["id_token"].as_str().unwrap())["idp"],
        json!("idp_oidc")
    );

    // ---- 8. Every refusal ----------------------------------------------------------------------
    let (status, headers, body) =
        login(&router, "rc_public_off", &json!({ "method": "anonymous" })).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(
        body,
        json!({
            "code": 7224,
            "message": "Auth is turned off for this project. Turn it on in the dashboard under Auth.",
        })
    );
    assert_sdk_response(&headers);

    let (status, _, body) = login(
        &router,
        "rc_public_noanon",
        &json!({ "method": "anonymous" }),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(
        body,
        json!({
            "code": 7224,
            "message": "Anonymous sign-in is turned off for this project.",
        })
    );

    let (status, _, body) = login(&router, PUBLIC_KEY, &json!({ "method": "password" })).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(
        body,
        json!({
            "code": 7224,
            "message": "Sign-in method \"password\" is not supported.",
        })
    );

    let (status, _, body) = login(&router, PUBLIC_KEY, &json!({ "method": "firebase" })).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    assert_eq!(
        body,
        json!({ "code": 7224, "message": "id_token is required." })
    );
    // An empty token is missing, like the TypeScript's `!o.idToken`.
    let (status, _, body) = login(
        &router,
        PUBLIC_KEY,
        &json!({ "method": "firebase", "id_token": "" }),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    assert_eq!(
        body,
        json!({ "code": 7224, "message": "id_token is required." })
    );

    let bad_signature = sign_jwt(
        &other_key,
        "fb",
        &firebase_claims("firebase-uid-1", "user-1"),
    );
    let (status, _, body) = login(
        &router,
        PUBLIC_KEY,
        &json!({ "method": "firebase", "id_token": bad_signature }),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    assert_eq!(
        body,
        json!({
            "code": 7224,
            "message": "The ID token's signature does not verify.",
        })
    );

    let wrong_issuer = sign_jwt(
        &firebase_key,
        "fb",
        &json!({
            "iss": "https://evil.example",
            "aud": "fbproj",
            "sub": "firebase-uid-1",
            "user_id": "user-1",
            "iat": now.timestamp() - 60,
            "exp": now.timestamp() + 5400,
            "auth_time": now.timestamp() - 120,
        }),
    );
    let (status, _, body) = login(
        &router,
        PUBLIC_KEY,
        &json!({ "method": "firebase", "id_token": wrong_issuer }),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    assert_eq!(
        body,
        json!({
            "code": 7224,
            "message": "The ID token's issuer is not this provider's.",
        })
    );

    let (status, _, body) = login(
        &router,
        "rc_public_noprov",
        &json!({ "method": "oidc", "id_token": oidc_token }),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(
        body,
        json!({
            "code": 7224,
            "message": "No enabled OpenID Connect provider is set up for this project.",
        })
    );

    let (status, _, body) = login(&router, PUBLIC_KEY, &json!({ "id_token": "x" })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        body,
        json!({
            "code": 7226,
            "message": "method is required: firebase, oidc or anonymous.",
        })
    );

    let (status, _, body) = call(
        &router,
        Method::POST,
        "/v1/auth/login",
        &[
            ("host", HOST),
            ("content-type", "application/json"),
            ("authorization", &format!("Bearer {PUBLIC_KEY}")),
        ],
        Some("[1]"),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        body,
        json!({ "code": 7226, "message": "The body must be a JSON object." })
    );

    // ---- 9. `/auth/token` rotates the refresh token the login issued --------------------------
    let token_router = router_at(&url, later, &idp);
    let (status, headers, body) = call(
        &token_router,
        Method::POST,
        "/v1/auth/token",
        &[
            ("host", HOST),
            ("x-forwarded-proto", "https"),
            ("content-type", "application/json"),
            ("authorization", &format!("Bearer {PUBLIC_KEY}")),
        ],
        Some(
            &json!({ "grant_type": "refresh_token", "refresh_token": firebase_refresh })
                .to_string(),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(headers.get("cache-control").unwrap(), "no-store");
    let rotated = body["refresh_token"]
        .as_str()
        .expect("rotated refresh")
        .to_owned();
    assert!(rotated.starts_with("frrf_"));
    assert_ne!(rotated, firebase_refresh);
    assert_eq!(body["scope"], json!("openid offline_access"));
    assert_eq!(body["expires_in"], json!(3600));
    assert_eq!(body["token_type"], json!("Bearer"));
    assert_eq!(
        payload(body["access_token"].as_str().unwrap())["rc.app_user_id"],
        json!("fb_user-1")
    );
    let rotated_row = client
        .query_one(
            "select previous_refresh_hash, last_used_at, revoked_at from identity_sessions \
             where refresh_hash = $1",
            &[&fr_db::models::sha256_hex(&rotated)],
        )
        .await
        .expect("the rotated session");
    assert_eq!(
        rotated_row.get::<_, Option<String>>("previous_refresh_hash"),
        Some(fr_db::models::sha256_hex(&firebase_refresh))
    );
    assert_eq!(rotated_row.get::<_, DateTime<Utc>>("last_used_at"), later);
    assert_eq!(
        rotated_row.get::<_, Option<DateTime<Utc>>>("revoked_at"),
        None
    );
    assert!(
        scalar(
            &client,
            "select count(*) as n from subscriber_tokens t join identity_sessions s \
         on s.id = t.session_id where s.refresh_hash = $1",
            Some(fr_db::models::sha256_hex(&rotated).as_str())
        )
        .await
            >= 2
    );

    // ---- The unversioned `/auth/login` is the app sign-in when it carries a key ---------------
    let (status, _, body) = call(
        &router,
        Method::POST,
        "/auth/login",
        &[
            ("host", HOST),
            ("x-forwarded-proto", "https"),
            ("content-type", "application/json"),
            ("authorization", &format!("Bearer {PUBLIC_KEY}")),
        ],
        Some(&json!({ "method": "anonymous" }).to_string()),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        body["refresh_token"]
            .as_str()
            .unwrap_or_default()
            .starts_with("frrf_")
    );
    // Without a key the dashboard's password handler keeps the path.
    let (status, _, _) = call(
        &router,
        Method::POST,
        "/auth/login",
        &[("host", HOST), ("content-type", "application/json")],
        Some(&json!({ "method": "anonymous" }).to_string()),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}
