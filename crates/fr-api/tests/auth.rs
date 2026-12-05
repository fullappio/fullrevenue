//! The dashboard sign-in endpoints against a real database:
//! `GET /auth/config`, `POST /auth/login`, `POST /auth/logout`, `POST /auth/logout/all` and
//! `GET /auth/me`.
//!
//! It opens a temp SQLite file with the generated schema, seeds a user whose password hash was
//! produced by the TypeScript `hashPassword` (PBKDF2-HMAC-SHA256, 100,000 iterations,
//! `pbkdf2$<iter>$<b64 salt>$<b64 hash>`), a project and a membership, and calls the axum router
//! with `tower::ServiceExt::oneshot` exactly like the Worker/self-host adapters.
//!
//! What it proves:
//! - the TypeScript hash format verifies; a wrong password, an unknown address and an account without
//!   a hash are the same exact 401;
//! - the session row and cookie: 43 alphanumeric characters stored as the row id, 30-day expiry,
//!   user agent, IP, method, `Max-Age=2592000; Path=/; HttpOnly; SameSite=Lax`, `Secure` on https;
//! - `/auth/config`: edition, open/closed sign-up (count of users), `signed_in`, `sso:false`;
//! - `/auth/me`: the full document the React/Leptos dashboards decode, including the nulls, the
//!   account flags, `projects[].createdAt` and the `last_seen_at` bookkeeping;
//! - the two-factor challenge row and shape (the code check itself is the next block);
//! - logout and logout-all: the exact bodies, the clearing cookie and the deleted rows;
//! - a wrong HTTP method is Hono's `404 Not Found`, and malformed login bodies are the exact 400.

use axum::Router;
use axum::body::Body;
use chrono::{DateTime, Utc};
use http::{HeaderMap, Method, Request, StatusCode, header};
use serde_json::{Value, json};
use tower::ServiceExt;

use fr_api::{AppState, Edition, EeConfig, SignupMode};
use fr_db::Client;
use fr_db::Executor;

use fr_test_support::{TestDb as TestDatabase, connect_ready};

/// The fixed request time: `2026-09-01T12:00:00.000Z`.
const NOW: &str = "2026-09-01T12:00:00Z";
/// `hashPassword("e2e-password-1", salt = 0x00..0x0f, 100000)` from Node 24's WebCrypto.
const TS_HASH: &str =
    "pbkdf2$100000$AAECAwQFBgcICQoLDA0ODw==$YZD1aGdRMKf5iQwEyzhKA5xkk0zoj8dwvWiSScbdJas=";
const TS_PASSWORD: &str = "e2e-password-1";

fn ts(value: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(value)
        .unwrap_or_else(|error| panic!("{value}: {error}"))
        .with_timezone(&Utc)
}

// ---- Seeding ------------------------------------------------------------------------------------

/// `usr_e2e` was created at `2026-08-15T09:30:00.123Z`; the sub-second digits prove `toISOString`'s
/// three millisecond digits survive the round trip.
const E2E_CREATED: &str = "2026-08-15T09:30:00.123Z";
const PROJECT_CREATED: &str = "2026-08-01T08:00:00Z";
const PROJECT_CREATED_ISO: &str = "2026-08-01T08:00:00.000Z";

async fn seed(client: &Client) {
    client
        .execute(
            "insert into users (id, email, name, password_hash, created_at) values \
             ('usr_e2e', 'e2e@fullrevenue.test', 'Demo owner', $1, $2)",
            &[&TS_HASH, &ts(E2E_CREATED)],
        )
        .await
        .expect("insert e2e user");
    // Two-factor on, an open email change and three recovery codes (one used): the non-null branches
    // of GET /auth/me.
    client
        .execute(
            "insert into users (id, email, name, password_hash, totp_secret, totp_enabled_at, \
             password_changed_at, created_at) values \
             ('usr_2fa', 'two@fullrevenue.test', 'Two Factor', $1, 'sealed-secret', $2, $3, $4)",
            &[
                &TS_HASH,
                &ts("2026-08-20T10:00:00Z"),
                &ts("2026-08-21T11:00:00Z"),
                &ts("2026-08-10T07:00:00Z"),
            ],
        )
        .await
        .expect("insert 2fa user");
    // An account that signs in with SSO: no password hash, so login never verifies anything.
    client
        .execute(
            "insert into users (id, email) values ('usr_nopass', 'sso@fullrevenue.test')",
            &[],
        )
        .await
        .expect("insert passwordless user");

    client
        .execute(
            "insert into projects (id, name, owner_user_id, created_at) values \
             ('proj_scanner', 'Scanner', 'usr_e2e', $1)",
            &[&ts(PROJECT_CREATED)],
        )
        .await
        .expect("insert project");
    client
        .execute(
            "insert into memberships (user_id, project_id, role) values \
             ('usr_e2e', 'proj_scanner', 'admin')",
            &[],
        )
        .await
        .expect("insert membership");

    // A session whose last_seen_at is ten minutes old: GET /auth/me must advance it to NOW.
    for (session, user, expires, seen) in [
        (
            "sess_stale",
            "usr_e2e",
            "2026-09-30T00:00:00Z",
            Some("2026-09-01T11:50:00Z"),
        ),
        ("sess_expired", "usr_e2e", "2026-09-01T11:59:59Z", None),
        (
            "sess_2fa",
            "usr_2fa",
            "2026-09-30T00:00:00Z",
            Some("2026-09-01T12:00:00Z"),
        ),
    ] {
        client
            .execute(
                "insert into sessions (id, user_id, expires_at, created_at, last_seen_at, method) \
                 values ($1, $2, $3, $4, $5, 'password')",
                &[
                    &session,
                    &user,
                    &ts(expires),
                    &ts(seen.unwrap_or(expires)),
                    &seen.map(ts),
                ],
            )
            .await
            .unwrap_or_else(|error| panic!("insert session {session}: {error}"));
    }

    for (hash, used) in [("code-a", false), ("code-b", false), ("code-c", true)] {
        client
            .execute(
                "insert into two_factor_recovery_codes (user_id, hash, used_at, created_at) values \
                 ('usr_2fa', $1, $2, $3)",
                &[
                    &hash,
                    &used.then(|| ts("2026-08-25T09:00:00Z")),
                    &ts("2026-08-20T10:05:00Z"),
                ],
            )
            .await
            .expect("insert recovery code");
    }
    // `pendingEmailChange` reads the newest open link for the account's current address.
    client
        .execute(
            "insert into auth_tokens (hash, kind, user_id, email, new_email, expires_at, created_at) \
             values ('emailchange-old', 'email_change', 'usr_2fa', 'two@fullrevenue.test', \
             'old@fullrevenue.test', $1, $2)",
            &[
                &ts("2026-09-01T13:00:00Z"),
                &ts("2026-08-31T10:00:00Z"),
            ],
        )
        .await
        .expect("insert old email token");
    client
        .execute(
            "insert into auth_tokens (hash, kind, user_id, email, new_email, expires_at, created_at) \
             values ('emailchange-new', 'email_change', 'usr_2fa', 'two@fullrevenue.test', \
             'new@fullrevenue.test', $1, $2)",
            &[
                &ts("2026-09-01T13:00:00Z"),
                &ts("2026-09-01T09:00:00Z"),
            ],
        )
        .await
        .expect("insert new email token");
}

// ---- HTTP helpers -------------------------------------------------------------------------------

const USER_AGENT: &str = "Auth test/1.0 (https://github.com/fullappio/fullrevenue)";
const IP: &str = "203.0.113.9";

/// Calls the router once; `uri` may be origin-form (`/auth/login`) or absolute (`https://…`).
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

async fn login(
    router: &Router,
    uri: &str,
    email: &str,
    password: &str,
    headers: &[(&str, &str)],
) -> (StatusCode, HeaderMap, Value) {
    let body = json!({ "email": email, "password": password }).to_string();
    call(router, Method::POST, uri, headers, Some(&body)).await
}

/// The `fr_session` pair of the response (`fr_session=<value>`), panicking when absent.
fn session_cookie(headers: &HeaderMap) -> String {
    let cookie = headers
        .get_all(header::SET_COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .find(|value| value.starts_with("fr_session="))
        .expect("a Set-Cookie for fr_session");
    cookie.split(';').next().expect("name=value").to_owned()
}

fn cookie_parts(headers: &HeaderMap) -> Vec<String> {
    headers
        .get_all(header::SET_COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .find(|value| value.starts_with("fr_session="))
        .expect("a Set-Cookie for fr_session")
        .split(';')
        .map(|part| part.trim().to_owned())
        .collect()
}

async fn get_me(router: &Router, cookie: Option<&str>) -> (StatusCode, Value) {
    let headers: Vec<(&str, &str)> = cookie
        .map(|cookie| vec![("cookie", cookie)])
        .unwrap_or_default();
    let (status, _, body) = call(router, Method::GET, "/auth/me", &headers, None).await;
    (status, body)
}

// ---- The test -----------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn dashboard_auth_matches_the_typescript() {
    let database = TestDatabase::start_enterprise("").await;
    let url = database.url();

    let client = connect_ready(&url).await;
    seed(&client).await;
    drop(client);

    let now = ts(NOW);
    let router = fr_api::router_with_state(AppState::with_clock(&url, now));
    let login_headers = [("user-agent", USER_AGENT), ("cf-connecting-ip", IP)];
    let observer = connect_ready(&url).await;

    // 1. GET /auth/config, signed out: two seeded accounts on a self-hosted owner_only server close
    //    sign-up. `sso` is false: no enterprise extension is loaded.
    let (status, _, body) = call(&router, Method::GET, "/auth/config", &[], None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body,
        json!({
            "edition": "self-hosted",
            "signup": "closed",
            "signed_in": false,
            "sso": false,
        })
    );

    // 2. config follows the deployment: open sign-up, then Cloud (always open).
    let open =
        fr_api::router_with_state(AppState::with_clock(&url, now).with_signup(SignupMode::Open));
    let (_, _, body) = call(&open, Method::GET, "/auth/config", &[], None).await;
    assert_eq!(body["signup"], json!("open"));
    let cloud =
        fr_api::router_with_state(AppState::with_clock(&url, now).with_edition(Edition::Cloud));
    let (_, _, body) = call(&cloud, Method::GET, "/auth/config", &[], None).await;
    assert_eq!(body["edition"], json!("cloud"));
    assert_eq!(body["signup"], json!("open"));

    // 3. config with a session says signed_in and advances the five-minute last_seen_at.
    let (_, _, body) = call(
        &router,
        Method::GET,
        "/auth/config",
        &[("cookie", "fr_session=sess_stale")],
        None,
    )
    .await;
    assert_eq!(body["signed_in"], json!(true));
    let seen: Option<DateTime<Utc>> = observer
        .query_one(
            "select last_seen_at from sessions where id = 'sess_stale'",
            &[],
        )
        .await
        .unwrap()
        .get("last_seen_at");
    assert_eq!(seen, Some(now));

    // 4. A correct password logs in: {ok:true} and the exact Hono cookie attributes.
    let (status, headers, body) = login(
        &router,
        "/auth/login",
        "E2E@FullRevenue.Test ",
        TS_PASSWORD,
        &login_headers,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, json!({ "ok": true }));
    let parts = cookie_parts(&headers);
    assert_eq!(parts.len(), 5, "{parts:?}");
    // 32 random bytes are 43 base64 characters; `+` and `/` are stripped, so 1 to 43 remain.
    let id_len = parts[0].len() - "fr_session=".len();
    assert!((1..=43).contains(&id_len), "{parts:?}");
    let id = parts[0].trim_start_matches("fr_session=").to_owned();
    assert!(id.chars().all(|c| c.is_ascii_alphanumeric()), "{id}");
    assert_eq!(
        &parts[1..],
        ["Max-Age=2592000", "Path=/", "HttpOnly", "SameSite=Lax",]
    );

    // The row is the cookie value itself (the TypeScript contract), 30 days, with the request's
    // user agent and edge IP and method "password".
    let row = observer
        .query_one(
            "select user_id, expires_at, created_at, last_seen_at, user_agent, ip, method \
             from sessions where id = $1",
            &[&id],
        )
        .await
        .expect("session row");
    assert_eq!(row.get::<_, String>("user_id"), "usr_e2e");
    assert_eq!(
        row.get::<_, DateTime<Utc>>("expires_at"),
        now + chrono::Duration::days(30)
    );
    assert_eq!(row.get::<_, DateTime<Utc>>("created_at"), now);
    assert_eq!(
        row.get::<_, Option<DateTime<Utc>>>("last_seen_at"),
        Some(now)
    );
    assert_eq!(
        row.get::<_, Option<String>>("user_agent").as_deref(),
        Some(USER_AGENT)
    );
    assert_eq!(row.get::<_, Option<String>>("ip").as_deref(), Some(IP));
    assert_eq!(row.get::<_, String>("method"), "password");

    // Without headers the session stores null user agent and null IP.
    let (_, headers, _) = login(
        &router,
        "/auth/login",
        "e2e@fullrevenue.test",
        TS_PASSWORD,
        &[],
    )
    .await;
    let bare_id = session_cookie(&headers)
        .trim_start_matches("fr_session=")
        .to_owned();
    let row = observer
        .query_one(
            "select user_agent, ip from sessions where id = $1",
            &[&bare_id],
        )
        .await
        .expect("bare session row");
    assert_eq!(row.get::<_, Option<String>>("user_agent"), None);
    assert_eq!(row.get::<_, Option<String>>("ip"), None);

    // 5. An https URL adds Secure, in Hono's position (after HttpOnly, before SameSite).
    let (status, headers, _) = login(
        &router,
        "https://up.vocostar.com/auth/login",
        "e2e@fullrevenue.test",
        TS_PASSWORD,
        &login_headers,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        &cookie_parts(&headers)[1..],
        [
            "Max-Age=2592000",
            "Path=/",
            "HttpOnly",
            "Secure",
            "SameSite=Lax",
        ]
    );

    // 6. Bad credentials are one exact 401: wrong password, unknown address, account without a hash.
    for (email, password) in [
        ("e2e@fullrevenue.test", "wrong-password"),
        ("nobody@fullrevenue.test", TS_PASSWORD),
        ("sso@fullrevenue.test", "anything"),
    ] {
        let (status, headers, body) = login(&router, "/auth/login", email, password, &[]).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{email}");
        assert!(
            !headers.contains_key(header::SET_COOKIE),
            "{email} must not set a cookie"
        );
        assert_eq!(
            body,
            json!({
                "type": "authentication_error",
                "message": "Email or password is incorrect.",
            })
        );
    }

    // 7. Malformed bodies are the exact 400, and another method is Hono's plain 404.
    for body in [
        "{}",
        "not json",
        r#"{"email":"e2e@fullrevenue.test"}"#,
        r#"{"email":"not-an-email","password":"x"}"#,
        r#"{"email":"e2e@fullrevenue.test","password":""}"#,
    ] {
        let (status, _, answer) = call(
            &router,
            Method::POST,
            "/auth/login",
            &[("content-type", "application/json")],
            Some(body),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(
            answer,
            json!({
                "type": "invalid_request",
                "message": "Enter your email and password.",
            })
        );
    }
    let (status, headers, body) = call(&router, Method::GET, "/auth/login", &[], None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body, json!("404 Not Found"));
    assert_eq!(
        headers.get(header::CONTENT_TYPE).unwrap(),
        "text/plain; charset=UTF-8"
    );

    // 8. Two-factor on: a correct password returns the challenge (no session), with its row.
    let (status, headers, body) = login(
        &router,
        "/auth/login",
        "two@fullrevenue.test",
        TS_PASSWORD,
        &login_headers,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(!headers.contains_key(header::SET_COOKIE));
    assert_eq!(body["ok"], json!(false));
    assert_eq!(body["two_factor_required"], json!(true));
    assert_eq!(body["methods"], json!(["totp", "recovery_code"]));
    assert_eq!(
        body["message"],
        json!("Enter the 6-digit code from your authenticator app, or a recovery code.")
    );
    let challenge = body["challenge"].as_str().expect("challenge").to_owned();
    assert_eq!(challenge.len(), 43, "{challenge}");
    assert!(
        challenge
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'),
        "{challenge}"
    );
    let hash = fr_db::models::sha256_hex(&challenge);
    let row = observer
        .query_one(
            "select kind, user_id, email, expires_at from auth_tokens where hash = $1",
            &[&hash],
        )
        .await
        .expect("challenge row");
    assert_eq!(row.get::<_, String>("kind"), "two_factor");
    assert_eq!(row.get::<_, String>("user_id"), "usr_2fa");
    assert_eq!(row.get::<_, String>("email"), "two@fullrevenue.test");
    assert_eq!(
        row.get::<_, DateTime<Utc>>("expires_at"),
        now + chrono::Duration::minutes(10)
    );

    // 9. GET /auth/me: the whole document, nulls included, exactly as the dashboards decode it.
    let cookie = format!("fr_session={id}");
    let (status, body) = get_me(&router, Some(&cookie)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({
            "user": {
                "id": "usr_e2e",
                "email": "e2e@fullrevenue.test",
                "name": "Demo owner",
                "email_verified": false,
                "alert_emails": true,
                "integration_alert_emails": true,
                "insights_emails": true,
                "product_emails": true,
                "time_zone": null,
                "journey_path": null,
                "preferences": {
                    "theme": "system",
                    "tint": null,
                    "week_start": 1,
                    "display_currency": "USD",
                },
                "has_password": true,
                "two_factor": {
                    "enabled": false,
                    "enabled_at": null,
                    "recovery_codes_left": 0,
                },
                "pending_email": null,
                "password_changed_at": null,
                "created_at": ts(E2E_CREATED).timestamp_millis(),
            },
            "account": {
                "edition": "self-hosted",
                "plan": "none",
                "billing_ready": false,
                "gate": { "stage": "off", "live_at": null, "grace_ends_at": null },
                "project_gates": {},
                "billing_status": null,
                "email_verification_required": false,
                "features": {
                    "stripe_connect": true,
                    "benchmarks": false,
                    "insights_digest": false,
                },
            },
            "projects": [{
                "id": "proj_scanner",
                "name": "Scanner",
                "role": "admin",
                "createdAt": PROJECT_CREATED_ISO,
            }],
        })
    );

    // 10. The non-null branches: two-factor on, an open email change, three codes with one used.
    let (status, body) = get_me(&router, Some("fr_session=sess_2fa")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["user"]["email_verified"], json!(false));
    assert_eq!(
        body["user"]["two_factor"],
        json!({
            "enabled": true,
            "enabled_at": ts("2026-08-20T10:00:00Z").timestamp_millis(),
            "recovery_codes_left": 2,
        })
    );
    assert_eq!(
        body["user"]["pending_email"],
        json!({
            "email": "new@fullrevenue.test",
            "expires_at": ts("2026-09-01T13:00:00Z").timestamp_millis(),
        })
    );
    assert_eq!(
        body["user"]["password_changed_at"],
        json!(ts("2026-08-21T11:00:00Z").timestamp_millis())
    );
    assert_eq!(body["projects"], json!([]));

    // 11. Signed out, an unknown session and an expired one are the same 401.
    for cookie in [
        None,
        Some("fr_session=unknown"),
        Some("fr_session=sess_expired"),
    ] {
        let (status, body) = get_me(&router, cookie).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{cookie:?}");
        assert_eq!(
            body,
            json!({ "type": "authentication_error", "message": "Not signed in." })
        );
    }

    // 12. POST /auth/logout ends this browser's session and always clears the cookie.
    let (status, headers, body) = call(
        &router,
        Method::POST,
        "/auth/logout",
        &[("cookie", &cookie)],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, json!({ "ok": true }));
    assert_eq!(
        cookie_parts(&headers),
        ["fr_session=", "Max-Age=0", "Path=/"]
    );
    let remaining: i64 = observer
        .query_one("select count(*) from sessions where id = $1", &[&id])
        .await
        .unwrap()
        .get(0);
    assert_eq!(remaining, 0);
    // Without a cookie it still answers and still clears.
    let (status, headers, body) = call(&router, Method::POST, "/auth/logout", &[], None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, json!({ "ok": true }));
    assert_eq!(cookie_parts(&headers)[1..], ["Max-Age=0", "Path=/"]);

    // 13. POST /auth/logout/all: cross-site is refused before the session; signed out is 401; a
    //     dashboard request revokes every session of the user, this browser's included.
    let (status, _, body) = call(
        &router,
        Method::POST,
        "/auth/logout/all",
        &[
            ("sec-fetch-site", "cross-site"),
            ("cookie", "fr_session=sess_stale"),
        ],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(
        body,
        json!({
            "type": "authorization_error",
            "message": "Dashboard requests must come from the dashboard.",
        })
    );
    let (status, _, body) = call(&router, Method::POST, "/auth/logout/all", &[], None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(
        body,
        json!({ "type": "authentication_error", "message": "Not signed in." })
    );

    // Two more sessions for the same user, then revoke everything.
    for session in ["sess_other_1", "sess_other_2"] {
        observer
            .execute(
                "insert into sessions (id, user_id, expires_at, created_at, last_seen_at, method) \
                 values ($1, 'usr_e2e', $2, $3, $3, 'password')",
                &[&session, &ts("2026-09-30T00:00:00Z"), &now],
            )
            .await
            .expect("insert extra session");
    }
    let before: i64 = observer
        .query_one(
            "select count(*) from sessions where user_id = 'usr_e2e'",
            &[],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(
        before, 6,
        "sess_stale + sess_expired + two logins + the https login + two extras"
    );
    let (status, headers, body) = call(
        &router,
        Method::POST,
        "/auth/logout/all",
        &[
            ("sec-fetch-site", "same-origin"),
            ("cookie", "fr_session=sess_stale"),
        ],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, json!({ "ok": true, "sessions_revoked": 6 }));
    assert_eq!(
        cookie_parts(&headers),
        ["fr_session=", "Max-Age=0", "Path=/"]
    );
    let after: i64 = observer
        .query_one(
            "select count(*) from sessions where user_id = 'usr_e2e'",
            &[],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(after, 0);
    // The other account's session is untouched.
    let other: i64 = observer
        .query_one(
            "select count(*) from sessions where user_id = 'usr_2fa'",
            &[],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(other, 1);

    // 14. One more wrong method each: Hono's 404 rather than axum's 405.
    for (method, path) in [
        (Method::GET, "/auth/logout"),
        (Method::PUT, "/auth/me"),
        (Method::GET, "/auth/logout/all"),
    ] {
        let (status, _, body) = call(&router, method.clone(), path, &[], None).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{method} {path}");
        assert_eq!(body, json!("404 Not Found"));
    }
}

/// `GET /auth/me` under the three server configurations: the feature flags mirror the TypeScript
/// (`benchmarks: !!deps.benchmarks`, `insights_digest: !!deps.insightsDigest && !!deps.assistant`)
/// and a loaded enterprise extension adds its `enterprise` document with the person's organizations.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn me_flags_and_enterprise_follow_the_server_configuration() {
    let database = TestDatabase::start_enterprise("").await;
    let url = database.url();

    let client = connect_ready(&url).await;
    seed(&client).await;
    client
        .execute(
            "insert into ee_organizations (id, name, created_by, created_at, updated_at) \
             values ('org_acme', 'Acme', 'usr_e2e', $1, $1)",
            &[&ts(NOW)],
        )
        .await
        .expect("insert organization");
    client
        .execute(
            "insert into ee_org_members (org_id, user_id, role, created_at) \
             values ('org_acme', 'usr_e2e', 'admin', $1)",
            &[&ts(NOW)],
        )
        .await
        .expect("insert organization member");
    drop(client);

    let now = ts(NOW);
    let cookie = Some("fr_session=sess_stale");

    // 1. A self-hosted server with no flags and no enterprise extension: the TypeScript's defaults.
    let plain = fr_api::router_with_state(AppState::with_clock(&url, now));
    let (status, body) = get_me(&plain, cookie).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["account"]["features"],
        json!({ "stripe_connect": true, "benchmarks": false, "insights_digest": false })
    );
    assert_eq!(
        body.get("enterprise"),
        None,
        "no extension is loaded, so the TypeScript adds no key"
    );

    // 2. The e2e configuration: benchmarks and the digest on, a model key and EE development mode.
    let e2e = fr_api::router_with_state(
        AppState::with_clock(&url, now)
            .with_benchmarks(true)
            .with_insights_digest(true)
            .with_assistant(true)
            .with_enterprise(Some(EeConfig::development())),
    );
    let (status, body) = get_me(&e2e, cookie).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["account"]["features"],
        json!({ "stripe_connect": true, "benchmarks": true, "insights_digest": true })
    );
    let enterprise = &body["enterprise"];
    assert_eq!(enterprise["mode"], json!("development"));
    assert!(
        enterprise["features"]
            .as_array()
            .unwrap()
            .iter()
            .any(|feature| feature == "organizations")
    );
    assert_eq!(
        enterprise["organizations"],
        json!([{ "id": "org_acme", "name": "Acme", "role": "admin" }])
    );
    assert_eq!(
        enterprise.get("object"),
        None,
        "the nested document is `statusFor`, not `GET /v2/enterprise`"
    );

    // 3. Cloud: benchmarks and the digest are always on, the plan decides the enterprise features.
    let cloud = fr_api::router_with_state(
        AppState::with_clock(&url, now)
            .with_edition(Edition::Cloud)
            .with_enterprise(Some(EeConfig::cloud(fr_ee::plans::default_plans()))),
    );
    let (status, body) = get_me(&cloud, cookie).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["account"]["features"],
        json!({ "stripe_connect": true, "benchmarks": true, "insights_digest": true })
    );
    assert_eq!(body["account"]["plan"], json!("none"));
    assert_eq!(body["enterprise"]["mode"], json!("cloud"));
    assert_eq!(body["enterprise"]["plan"], json!("none"));
    assert_eq!(body["enterprise"]["features"], json!([]));
    assert_eq!(
        body["enterprise"]["organizations"][0]["id"],
        json!("org_acme")
    );
    let locked = body["enterprise"]["locked"].as_array().unwrap();
    assert_eq!(locked[0]["feature"], json!("organizations"));
    assert_eq!(locked[0]["plan"], json!("pro"));
}
