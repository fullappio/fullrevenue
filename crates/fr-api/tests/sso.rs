#![recursion_limit = "512"]

//! Single sign-on against a real database and a fake OpenID Connect identity provider.
//!
//! It opens a temp SQLite file with the generated schema, seeds [`SEED`](ee_sso_seed.sql) and calls
//! the axum router with `tower::ServiceExt::oneshot`, exactly like the Worker adapter.
//!
//! Ported from `ee/test/oidc.test.ts`, `ee/test/sso-enforcement.test.ts` and the SAML connection
//! parts of `ee/test/saml.test.ts`. What it proves:
//! - connection CRUD: the full document, the sealed client secret never returned, updates and the
//!   audit log; SAML settings, including IdP metadata XML and certificate normalization;
//! - the OIDC sign-in: discovery, the authorization URL with PKCE and nonce, the `fr_sso` bind
//!   cookie, the token exchange (`client_secret_basic` and `client_secret_post`), `id_token`
//!   verification, JIT provisioning, the membership groups, the session and `ee_sso_sessions`;
//! - every refusal: nonce, audience, azp, issuer, expiry, signature, unverified email, unverified
//!   domain, a reused state, a callback from another browser, a disabled connection, an unknown
//!   address, and the rate limit;
//! - verified domains: add, verify over DNS, remove, public providers, another organization's
//!   verified claim (409) and its unverified one (replaced);
//! - enforced single sign-on: password sign-in refused with the dashboard's `sso_required` body,
//!   owners keep break-glass, the SSO session gets in, and the only enabled connection cannot be
//!   turned off or deleted;
//! - SAML: the SP metadata, the start redirect with a deflated `AuthnRequest`, and the assertion
//!   consumer against a test identity provider generated in the tests (`fr-ee/tests/saml_idp`):
//!   the person signed in, an answer from another browser, a reused request, a replayed
//!   assertion, a tampered response and IdP-initiated sign-in on and off.
//!
//! Fixed clock: `2026-09-01T12:00:00Z`.

mod ee_common;
#[path = "../../fr-ee/tests/saml_idp/mod.rs"]
mod saml_idp;

use std::sync::Arc;

use chrono::Utc;
use http::{Method, StatusCode};

use serde_json::{Value, json};

use fr_db::Executor;

use ee_common::{
    CLIENT_ID, CLIENT_SECRET, FakeTransport, ISSUER, PUBLIC_URL, app, call, database, error_body,
    get, now, state,
};

const SEED: &str = include_str!("sqlite/ee_sso_seed.sql");
const ORG: &str = "org_sso_acme";
const CONNECTIONS: &str = "/v2/organizations/org_sso_acme/sso/connections";
const DOMAINS: &str = "/v2/organizations/org_sso_acme/sso/domains";
const OWNER: &str = "fr_session=sess_sso_owner";
const ADA: &str = "fr_session=sess_sso_ada";
const MIA: &str = "fr_session=sess_sso_mia";
const OUTSIDER: &str = "fr_session=sess_sso_outsider";

fn oidc_body() -> Value {
    json!({
        "kind": "oidc",
        "name": "Acme IdP",
        "enabled": true,
        "oidc": {
            "issuer": ISSUER,
            "client_id": CLIENT_ID,
            "client_secret": CLIENT_SECRET,
            "groups_claim": "groups",
        },
    })
}

async fn create_oidc(router: &axum::Router) -> String {
    let (status, body, _) = call(
        router,
        Method::POST,
        CONNECTIONS,
        &[("cookie", OWNER)],
        Some(&oidc_body()),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    body["id"].as_str().expect("connection id").to_owned()
}

/// Starts a sign-in and returns the bind cookie value and the identity provider URL.
async fn start(router: &axum::Router, path: &str) -> (String, String) {
    let (status, _, headers) = call(router, Method::GET, path, &[], None).await;
    assert_eq!(status, StatusCode::SEE_OTHER, "{headers:?}");
    let location = headers["location"].to_str().expect("location").to_owned();
    let cookie = headers
        .get_all("set-cookie")
        .iter()
        .filter_map(|value| value.to_str().ok())
        .find(|value| value.starts_with("fr_sso="))
        .expect("fr_sso cookie")
        .split(';')
        .next()
        .expect("cookie pair")
        .to_owned();
    (cookie, location)
}

async fn callback(
    router: &axum::Router,
    connection_id: &str,
    code: &str,
    state_param: &str,
    cookie: Option<&str>,
) -> (StatusCode, Value, http::HeaderMap) {
    let path = format!("/sso/oidc/{connection_id}/callback?code={code}&state={state_param}");
    let headers: Vec<(&str, &str)> = cookie
        .map(|cookie| vec![("cookie", cookie)])
        .unwrap_or_default();
    call(router, Method::GET, &path, &headers, None).await
}

fn redirect_target(headers: &http::HeaderMap) -> String {
    headers["location"].to_str().expect("location").to_owned()
}

/// The failure row written last. The clock is frozen for the whole test, so `occurred_at` cannot
/// order the rows; SQLite's implicit `rowid` is insertion order for these appends (the TypeScript's
/// Postgres query uses the heap position, `ctid`).
const LAST_FAILURE_SQL: &str = "select data from ee_org_audit_logs where org_id = $1 and \
     action = 'sso_sign_in_failed' order by rowid desc limit 1";

async fn last_failure(client: &fr_db::Client, org_id: &str) -> String {
    let row = client
        .query_opt(LAST_FAILURE_SQL, &[&org_id])
        .await
        .expect("audit query");
    row.and_then(|row| {
        let data: Value = row.get("data");
        data.get("reason")
            .and_then(Value::as_str)
            .map(str::to_owned)
    })
    .unwrap_or_default()
}

async fn count(client: &fr_db::Client, sql: &str, params: &[&dyn fr_db::Param]) -> i64 {
    client.query_one(sql, params).await.expect("count").get(0)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn connections_crud_sealed_secret_and_audit() {
    let (_database, url) = database(SEED).await;
    let transport = Arc::new(FakeTransport::new());
    let router = app(state(&url, transport));
    let ms = now().timestamp_millis();

    // ---- Create -------------------------------------------------------------------------------
    let (status, body, _) = call(
        &router,
        Method::POST,
        CONNECTIONS,
        &[("cookie", OWNER)],
        Some(&oidc_body()),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let id = body["id"].as_str().expect("id").to_owned();
    assert_eq!(body["object"], "sso_connection");
    assert_eq!(body["org_id"], ORG);
    assert_eq!(body["kind"], "oidc");
    assert_eq!(body["name"], "Acme IdP");
    assert_eq!(body["enabled"], true);
    assert_eq!(body["jit"], true);
    assert_eq!(body["created_at"], ms);
    assert_eq!(body["updated_at"], ms);
    assert_eq!(
        body["oidc"],
        json!({
            "issuer": ISSUER,
            "client_id": CLIENT_ID,
            "scopes": ["openid", "email", "profile"],
            "groups_claim": "groups",
            "has_client_secret": true,
        })
    );
    assert_eq!(
        body["sp"],
        json!({
            "redirect_uri": format!("{PUBLIC_URL}/sso/oidc/{id}/callback"),
            "start_url": format!("{PUBLIC_URL}/sso/connections/{id}/start"),
        })
    );
    assert!(!body.to_string().contains(CLIENT_SECRET));

    let client = fr_db::connect(&url).await.expect("connection");
    let secret: Option<String> = client
        .query_one(
            "select secret from ee_sso_connections where id = $1",
            &[&id],
        )
        .await
        .expect("secret")
        .get(0);
    let secret = secret.expect("sealed secret");
    assert!(secret.starts_with("v1:"), "{secret}");
    assert!(!secret.contains(CLIENT_SECRET));

    // ---- Read ---------------------------------------------------------------------------------
    let (status, list) = get(&router, CONNECTIONS, Some(OWNER)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(list["object"], "list");
    assert_eq!(list["url"], CONNECTIONS);
    assert_eq!(list["next_page"], Value::Null);
    assert_eq!(list["items"].as_array().expect("items").len(), 1);

    let (status, shown) = get(&router, &format!("{CONNECTIONS}/{id}"), Some(OWNER)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(shown, body);

    // ---- Update -------------------------------------------------------------------------------
    let (status, updated, _) = call(
        &router,
        Method::POST,
        &format!("{CONNECTIONS}/{id}"),
        &[("cookie", OWNER)],
        Some(&json!({
            "name": "Acme prod",
            "jit": false,
            "oidc": { "groups_claim": "roles", "scopes": ["openid", "email", "groups"] },
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{updated}");
    assert_eq!(updated["name"], "Acme prod");
    assert_eq!(updated["jit"], false);
    assert_eq!(updated["updated_at"], ms);
    assert_eq!(updated["oidc"]["issuer"], ISSUER);
    assert_eq!(updated["oidc"]["groups_claim"], "roles");
    assert_eq!(
        updated["oidc"]["scopes"],
        json!(["openid", "email", "groups"])
    );
    assert_eq!(updated["oidc"]["has_client_secret"], true);

    // Changing the kind's own object is refused.
    let (status, refusal, _) = call(
        &router,
        Method::POST,
        &format!("{CONNECTIONS}/{id}"),
        &[("cookie", OWNER)],
        Some(&json!({ "saml": { "groups_attribute": "memberOf" } })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(refusal["param"], "saml");
    assert_eq!(
        refusal["message"],
        "This is an OpenID Connect connection; send oidc."
    );

    // An empty client secret clears it; `has_client_secret` follows.
    let (status, cleared, _) = call(
        &router,
        Method::POST,
        &format!("{CONNECTIONS}/{id}"),
        &[("cookie", OWNER)],
        Some(&json!({ "oidc": { "client_secret": null } })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(cleared["oidc"]["has_client_secret"], false);

    // ---- Audit --------------------------------------------------------------------------------
    let actions: Vec<String> = client
        .query(
            "select action from ee_org_audit_logs where org_id = $1 order by occurred_at, id",
            &[&ORG],
        )
        .await
        .expect("audit")
        .iter()
        .map(|row| row.get("action"))
        .collect();
    assert!(
        actions.contains(&"sso_connection_created".to_owned()),
        "{actions:?}"
    );
    assert!(
        actions.contains(&"sso_connection_updated".to_owned()),
        "{actions:?}"
    );
    let data: Value = client
        .query_one(
            "select data from ee_org_audit_logs where action = 'sso_connection_updated' \
             order by occurred_at desc limit 1",
            &[],
        )
        .await
        .expect("update audit")
        .get("data");
    assert_eq!(
        data["changed"],
        json!(["name", "jit", "oidc.groups_claim", "oidc.scopes"])
    );

    // ---- Delete -------------------------------------------------------------------------------
    let (status, deleted, _) = call(
        &router,
        Method::DELETE,
        &format!("{CONNECTIONS}/{id}"),
        &[("cookie", OWNER)],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        deleted,
        json!({ "object": "sso_connection", "id": id, "deleted": true })
    );
    let (status, missing) = get(&router, &format!("{CONNECTIONS}/{id}"), Some(OWNER)).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(
        missing,
        error_body(
            "resource_missing",
            "Connection not found.",
            StatusCode::NOT_FOUND
        )
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn oidc_sign_in_provisions_the_person_and_creates_a_session() {
    let (_database, url) = database(SEED).await;
    let transport = Arc::new(FakeTransport::new());
    let router = app(state(&url, transport.clone()));
    let id = create_oidc(&router).await;

    // The sign-in page learns whether an address uses SSO, and where to send it.
    let (status, lookup, _) = call(
        &router,
        Method::POST,
        "/sso/lookup",
        &[],
        Some(&json!({ "email": "Olivia@acme.test", "next": "/projects" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        lookup,
        json!({ "sso": true, "url": "/sso/start?email=olivia%40acme.test&next=%2Fprojects" })
    );
    let (status, unknown, _) = call(
        &router,
        Method::POST,
        "/sso/lookup",
        &[],
        Some(&json!({ "email": "cara@contractor.test" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(unknown, json!({ "sso": false }));

    // ---- Start --------------------------------------------------------------------------------
    let (bind, location) = start(
        &router,
        "/sso/start?email=olivia%40acme.test&next=%2Fprojects",
    )
    .await;
    assert!(
        location.starts_with(&format!("{ISSUER}/authorize?")),
        "{location}"
    );
    let authorized = transport.authorize(&location, "olivia@acme.test");
    assert_eq!(
        authorized.params.get("response_type").map(String::as_str),
        Some("code")
    );
    assert_eq!(
        authorized.params.get("client_id").map(String::as_str),
        Some(CLIENT_ID)
    );
    assert_eq!(
        authorized.params.get("redirect_uri").map(String::as_str),
        Some(format!("{PUBLIC_URL}/sso/oidc/{id}/callback").as_str())
    );
    assert_eq!(
        authorized.params.get("scope").map(String::as_str),
        Some("openid email profile")
    );
    assert_eq!(
        authorized
            .params
            .get("code_challenge_method")
            .map(String::as_str),
        Some("S256")
    );
    assert_eq!(
        authorized.params.get("login_hint").map(String::as_str),
        Some("olivia@acme.test")
    );
    assert!(authorized.params.contains_key("code_challenge"));
    assert!(authorized.state.starts_with("st_"));

    // ---- Callback -----------------------------------------------------------------------------
    let (status, body, headers) = callback(
        &router,
        &id,
        &authorized.code,
        &authorized.state,
        Some(&bind),
    )
    .await;
    assert_eq!(status, StatusCode::SEE_OTHER, "{body:?}");
    assert_eq!(redirect_target(&headers), "/projects");
    let session = headers
        .get_all("set-cookie")
        .iter()
        .filter_map(|value| value.to_str().ok())
        .find(|value| value.starts_with("fr_session="))
        .expect("session cookie")
        .split(';')
        .next()
        .expect("cookie pair")
        .to_owned();
    assert!(session.starts_with("fr_session="));
    let session_cookie = session.clone();

    // The token endpoint saw `client_secret_basic`.
    let calls = transport.token_calls();
    let (authorization, form) = calls.last().expect("token call");
    assert_eq!(
        authorization.as_deref(),
        Some(fr_ee::sso::oidc::basic_credential(CLIENT_ID, CLIENT_SECRET).as_str())
    );
    assert_eq!(form.get("client_secret"), None);
    assert_eq!(
        form.get("grant_type").map(String::as_str),
        Some("authorization_code")
    );

    // ---- Provisioning -------------------------------------------------------------------------
    let client = fr_db::connect(&url).await.expect("connection");
    let user = client
        .query_one(
            "select id, email, name, password_hash, email_verified_at from users where email = $1",
            &[&"olivia@acme.test"],
        )
        .await
        .expect("account");
    let user_id: String = user.get("id");
    assert_eq!(
        user.get::<_, Option<String>>("name").as_deref(),
        Some("Olivia Idp")
    );
    assert_eq!(user.get::<_, Option<String>>("password_hash"), None);
    assert!(
        user.get::<_, Option<chrono::DateTime<Utc>>>("email_verified_at")
            .is_some()
    );
    let member = client
        .query_one(
            "select role, source, active, sso_groups, last_sso_at from ee_org_members \
             where org_id = $1 and user_id = $2",
            &[&ORG, &user_id],
        )
        .await
        .expect("membership");
    assert_eq!(member.get::<_, String>("role"), "member");
    assert_eq!(member.get::<_, String>("source"), "sso");
    assert!(member.get::<_, bool>("active"));
    assert_eq!(
        member.get::<_, Vec<String>>("sso_groups"),
        vec!["Engineering"]
    );
    assert_eq!(
        member.get::<_, Option<chrono::DateTime<Utc>>>("last_sso_at"),
        Some(now())
    );
    assert_eq!(
        count(
            &client,
            "select count(*) from ee_sso_sessions where user_id = $1 and org_id = $2",
            &[&user_id, &ORG],
        )
        .await,
        1
    );
    let data: Value = client
        .query_one(
            "select data from ee_org_audit_logs where action = 'sso_sign_in' limit 1",
            &[],
        )
        .await
        .expect("sign-in audit")
        .get("data");
    assert_eq!(data["email"], "olivia@acme.test");
    assert_eq!(data["account_created"], true);
    assert_eq!(data["groups"], json!(["Engineering"]));
    assert_eq!(data["kind"], "oidc");

    // The session signs the dashboard in.
    let (status, me) = get(&router, "/auth/me", Some(&session_cookie)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(me["user"]["email"], "olivia@acme.test");
    assert_eq!(me["user"]["email_verified"], true);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn oidc_refusals_audit_the_reason_and_never_sign_in() {
    let (_database, url) = database(SEED).await;
    let transport = Arc::new(FakeTransport::new());
    let router = app(state(&url, transport.clone()));
    let id = create_oidc(&router).await;
    let client = fr_db::connect(&url).await.expect("connection");

    // Every case: a fresh start, the IdP answers with a broken claim, the callback is refused.
    for (claims, reason) in [
        (json!({ "nonce": "not-the-nonce" }), "nonce"),
        (json!({ "aud": "someone-else" }), "aud"),
        (
            json!({ "aud": [CLIENT_ID, "other"], "azp": "other" }),
            "azp",
        ),
        (json!({ "iss": "https://evil.example" }), "iss"),
        (
            json!({
                "iat": now().timestamp() - 3600,
                "exp": now().timestamp() - 600,
            }),
            "exp",
        ),
        (json!({ "email_verified": false }), "not verified"),
    ] {
        transport.set_next_claims(claims.clone());
        let (bind, location) = start(&router, "/sso/start?email=mia%40acme.test").await;
        let authorized = transport.authorize(&location, "mia@acme.test");
        let (status, _, headers) = callback(
            &router,
            &id,
            &authorized.code,
            &authorized.state,
            Some(&bind),
        )
        .await;
        assert_eq!(status, StatusCode::SEE_OTHER, "{claims}");
        assert!(
            !headers
                .get_all("set-cookie")
                .iter()
                .filter_map(|value| value.to_str().ok())
                .any(|value| value.starts_with("fr_session=")),
            "{claims}"
        );
        let target = redirect_target(&headers);
        assert!(target.starts_with("/login?sso_error="), "{target}");
        assert!(
            last_failure(&client, ORG).await.contains(reason),
            "{claims}: {}",
            last_failure(&client, ORG).await
        );
    }

    // A signature from another key.
    transport.sign_with_another_key();
    let (bind, location) = start(&router, "/sso/start?email=mia%40acme.test").await;
    let authorized = transport.authorize(&location, "mia@acme.test");
    let (_, _, headers) = callback(
        &router,
        &id,
        &authorized.code,
        &authorized.state,
        Some(&bind),
    )
    .await;
    assert!(redirect_target(&headers).starts_with("/login?sso_error="));
    assert!(
        last_failure(&client, ORG)
            .await
            .to_lowercase()
            .contains("signature")
    );

    // An address on a domain the organization did not verify.
    let (bind, location) = start(&router, "/sso/start?email=mia%40acme.test").await;
    let authorized = transport.authorize(&location, "olivia@elsewhere.test");
    let (_, _, headers) = callback(
        &router,
        &id,
        &authorized.code,
        &authorized.state,
        Some(&bind),
    )
    .await;
    assert_eq!(
        redirect_target(&headers),
        "/login?sso_error=domain_not_verified"
    );
    assert!(
        last_failure(&client, ORG)
            .await
            .contains("not verified by this organization")
    );

    // No one was created or signed in.
    assert_eq!(
        count(
            &client,
            "select count(*) from users where email = 'olivia@elsewhere.test'",
            &[]
        )
        .await,
        0
    );
    assert_eq!(
        count(
            &client,
            "select count(*) from sessions where method = 'sso'",
            &[]
        )
        .await,
        0
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn oidc_state_is_single_use_and_bound_to_the_browser() {
    let (_database, url) = database(SEED).await;
    let transport = Arc::new(FakeTransport::new());
    let router = app(state(&url, transport.clone()));
    let id = create_oidc(&router).await;
    let client = fr_db::connect(&url).await.expect("connection");

    // A state used twice is refused: the second code is fresh, the state is gone.
    let (bind, location) = start(&router, "/sso/start?email=mia%40acme.test").await;
    let first = transport.authorize(&location, "mia@acme.test");
    let (status, _, headers) = callback(&router, &id, &first.code, &first.state, Some(&bind)).await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    assert_eq!(redirect_target(&headers), "/");
    let again = transport.authorize(&location, "mia@acme.test");
    let (_, _, headers) = callback(&router, &id, &again.code, &first.state, Some(&bind)).await;
    assert_eq!(redirect_target(&headers), "/login?sso_error=failed");
    assert!(last_failure(&client, ORG).await.contains("state"));

    // A callback in another browser is refused and does not consume the state: the browser that
    // started the sign-in can still finish.
    let (bind, location) = start(&router, "/sso/start?email=mia%40acme.test").await;
    let authorized = transport.authorize(&location, "mia@acme.test");
    let (_, _, headers) = callback(&router, &id, &authorized.code, &authorized.state, None).await;
    assert_eq!(redirect_target(&headers), "/login?sso_error=other_browser");
    assert!(last_failure(&client, ORG).await.contains("another browser"));
    let (status, _, headers) = callback(
        &router,
        &id,
        &transport.authorize(&location, "mia@acme.test").code,
        &authorized.state,
        Some(&bind),
    )
    .await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    assert_eq!(redirect_target(&headers), "/");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn client_secret_post_providers_get_the_secret_in_the_form() {
    let (_database, url) = database(SEED).await;
    let transport = Arc::new(FakeTransport::new());
    transport.set_token_endpoint_methods(&["client_secret_post"]);
    let router = app(state(&url, transport.clone()));
    let id = create_oidc(&router).await;

    let (bind, location) = start(&router, "/sso/start?email=mia%40acme.test").await;
    let authorized = transport.authorize(&location, "mia@acme.test");
    let (status, _, _) = callback(
        &router,
        &id,
        &authorized.code,
        &authorized.state,
        Some(&bind),
    )
    .await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    let calls = transport.token_calls();
    let (authorization, form) = calls.last().expect("token call");
    assert_eq!(authorization.as_deref(), None);
    assert_eq!(form.get("client_id").map(String::as_str), Some(CLIENT_ID));
    assert_eq!(
        form.get("client_secret").map(String::as_str),
        Some(CLIENT_SECRET)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn enforced_sso_refuses_passwords_keeps_owner_break_glass_and_gates_connections() {
    let (_database, url) = database(SEED).await;
    let transport = Arc::new(FakeTransport::new());
    let router = app(state(&url, transport.clone()));
    let id = create_oidc(&router).await;

    // Enforcement needs an enabled connection and a verified domain.
    let (status, body, _) = call(
        &router,
        Method::POST,
        "/v2/organizations/org_sso_acme",
        &[("cookie", OWNER)],
        Some(&json!({ "sso_enforced": true })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["sso_enforced"], true);

    // `/auth/config` offers SSO.
    let (status, config) = get(&router, "/auth/config", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(config["sso"], true);

    // Password sign-in is refused for the verified domain, with the dashboard's body.
    let (status, refusal, _) = call(
        &router,
        Method::POST,
        "/auth/login",
        &[],
        Some(&json!({ "email": "mia@acme.test", "password": "whatever" })),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(
        refusal,
        json!({
            "type": "sso_required",
            "message": "Acme requires single sign-on for @acme.test addresses.",
            "sso_url": "/sso/start?email=mia%40acme.test",
        })
    );

    // Other domains and the organization's owner keep the password path (break-glass fails on the
    // password itself, 401, never on the SSO policy).
    for email in ["cara@contractor.test", "owner@acme.test"] {
        let (status, body, _) = call(
            &router,
            Method::POST,
            "/auth/login",
            &[],
            Some(&json!({ "email": email, "password": "whatever" })),
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{email}: {body}");
    }

    // A member's password session cannot manage the organization; the owner's can.
    let (status, denied) = get(&router, "/v2/organizations/org_sso_acme/members", Some(MIA)).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(
        denied["message"]
            .as_str()
            .unwrap_or_default()
            .contains("single sign-on")
    );
    let (status, _) = get(
        &router,
        "/v2/organizations/org_sso_acme/members",
        Some(OWNER),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // The SSO session gets in.
    let (bind, location) = start(&router, "/sso/start?email=mia%40acme.test").await;
    let authorized = transport.authorize(&location, "mia@acme.test");
    let (_, _, headers) = callback(
        &router,
        &id,
        &authorized.code,
        &authorized.state,
        Some(&bind),
    )
    .await;
    let session = headers
        .get_all("set-cookie")
        .iter()
        .filter_map(|value| value.to_str().ok())
        .find(|value| value.starts_with("fr_session="))
        .expect("session cookie")
        .split(';')
        .next()
        .expect("cookie pair")
        .to_owned();
    let (status, _) = get(
        &router,
        "/v2/organizations/org_sso_acme/members",
        Some(&session),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // The only enabled connection cannot be turned off or deleted while SSO is required.
    let (status, body, _) = call(
        &router,
        Method::POST,
        &format!("{CONNECTIONS}/{id}"),
        &[("cookie", OWNER)],
        Some(&json!({ "enabled": false })),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(body["param"], "enabled");
    assert_eq!(
        body["message"],
        "This organization requires single sign-on and this is its only enabled connection. \
         Turn off required single sign-on first."
    );
    let (status, body, _) = call(
        &router,
        Method::DELETE,
        &format!("{CONNECTIONS}/{id}"),
        &[("cookie", OWNER)],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(body["param"], "enabled");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn domains_are_added_verified_over_dns_and_removed() {
    let (_database, url) = database(SEED).await;
    let transport = Arc::new(FakeTransport::new());
    let router = app(state(&url, transport.clone()));

    // Public providers and malformed names are refused.
    for (domain, message) in [
        (
            "gmail.com",
            "gmail.com is a public email provider. Add a domain your organization owns.",
        ),
        (
            "Outlook.com",
            "outlook.com is a public email provider. Add a domain your organization owns.",
        ),
        ("not a domain", "Enter a domain such as example.com."),
    ] {
        let (status, body, _) = call(
            &router,
            Method::POST,
            DOMAINS,
            &[("cookie", OWNER)],
            Some(&json!({ "domain": domain })),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{domain}");
        assert_eq!(body["type"], "parameter_error");
        assert_eq!(body["param"], "domain");
        assert_eq!(body["message"], message);
    }

    // A name is normalized (lower case, trailing dot) and comes with its TXT record.
    let (status, added, _) = call(
        &router,
        Method::POST,
        DOMAINS,
        &[("cookie", OWNER)],
        Some(&json!({ "domain": "Scanner.test." })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{added}");
    assert_eq!(added["object"], "sso_domain");
    assert_eq!(added["domain"], "scanner.test");
    assert_eq!(added["verified"], false);
    assert_eq!(added["verified_at"], Value::Null);
    assert_eq!(added["txt_record"]["type"], "TXT");
    assert_eq!(added["txt_record"]["name"], "_fullrevenue-sso.scanner.test");
    let value = added["txt_record"]["value"].as_str().expect("txt value");
    assert!(
        value.starts_with("fullrevenue-sso-verification=") && value.len() == 29 + 32,
        "{value}"
    );

    // Without the record the check reports the missing value.
    let (status, missing, _) = call(
        &router,
        Method::POST,
        &format!("{DOMAINS}/scanner.test/actions/verify"),
        &[("cookie", OWNER)],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(missing["verified"], false);
    assert!(
        missing["last_error"]
            .as_str()
            .unwrap_or_default()
            .contains("was not found"),
        "{missing}"
    );

    // With it, the domain verifies, and the check reports the records it read.
    transport.set_dns("_fullrevenue-sso.scanner.test", &["v=spf1 -all", value]);
    let (status, verified, _) = call(
        &router,
        Method::POST,
        &format!("{DOMAINS}/scanner.test/actions/verify"),
        &[("cookie", OWNER)],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(verified["verified"], true);
    assert_eq!(verified["last_error"], Value::Null);
    assert_eq!(verified["found"]["txt"], json!(["v=spf1 -all", value]));
    assert_eq!(verified["verified_at"], now().timestamp_millis());

    // The list carries it, and removing it empties the list again.
    let (status, list) = get(&router, DOMAINS, Some(OWNER)).await;
    assert_eq!(status, StatusCode::OK);
    let names: Vec<&str> = list["items"]
        .as_array()
        .expect("items")
        .iter()
        .filter_map(|item| item["domain"].as_str())
        .collect();
    assert_eq!(names, ["acme.test", "scanner.test"]);
    let (status, deleted, _) = call(
        &router,
        Method::DELETE,
        &format!("{DOMAINS}/scanner.test"),
        &[("cookie", OWNER)],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        deleted,
        json!({ "object": "sso_domain", "domain": "scanner.test", "deleted": true })
    );
    let (_, list) = get(&router, DOMAINS, Some(OWNER)).await;
    assert_eq!(list["items"].as_array().expect("items").len(), 1);

    // Another organization's verified domain is a 409; its unverified claim does not block, and the
    // real owner's later claim replaces it.
    let (status, body, _) = call(
        &router,
        Method::POST,
        DOMAINS,
        &[("cookie", OWNER)],
        Some(&json!({ "domain": "other.test" })),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["type"], "resource_already_exists");
    assert_eq!(body["param"], "domain");

    let (status, claim, _) = call(
        &router,
        Method::POST,
        DOMAINS,
        &[("cookie", OWNER)],
        Some(&json!({ "domain": "beta.test" })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    assert_ne!(
        claim["txt_record"]["value"],
        "fullrevenue-sso-verification=token_beta_seed"
    );
    // The previous claimant's own row is gone.
    let (status, _, _) = call(
        &router,
        Method::POST,
        "/v2/organizations/org_sso_other/sso/domains/beta.test/actions/verify",
        &[("cookie", OUTSIDER)],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn saml_connections_are_managed_and_serve_their_metadata() {
    let (_database, url) = database(SEED).await;
    let transport = Arc::new(FakeTransport::new());
    let router = app(state(&url, transport));
    let certificate = include_str!("../../fr-ee/tests/fixtures/idp-certificate.txt").trim();
    let metadata = format!(
        r#"<?xml version="1.0"?><md:EntityDescriptor xmlns:md="urn:oasis:names:tc:SAML:2.0:metadata" xmlns:ds="http://www.w3.org/2000/09/xmldsig#" entityID="https://idp.example.test/saml/metadata"><md:IDPSSODescriptor protocolSupportEnumeration="urn:oasis:names:tc:SAML:2.0:protocol"><md:KeyDescriptor use="signing"><ds:KeyInfo><ds:X509Data><ds:X509Certificate>{certificate}</ds:X509Certificate></ds:X509Data></ds:KeyInfo></md:KeyDescriptor><md:SingleSignOnService Binding="urn:oasis:names:tc:SAML:2.0:bindings:HTTP-Redirect" Location="https://idp.example.test/saml/sso"/></md:IDPSSODescriptor></md:EntityDescriptor>"#
    );

    let (status, body, _) = call(
        &router,
        Method::POST,
        CONNECTIONS,
        &[("cookie", OWNER)],
        Some(&json!({
            "kind": "saml",
            "name": "Okta",
            "enabled": true,
            "saml": { "metadata_xml": metadata },
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let id = body["id"].as_str().expect("id").to_owned();
    assert_eq!(body["enabled"], true);
    assert_eq!(body["jit"], true);
    assert_eq!(
        body["saml"]["idp_entity_id"],
        "https://idp.example.test/saml/metadata"
    );
    assert_eq!(
        body["saml"]["idp_sso_url"],
        "https://idp.example.test/saml/sso"
    );
    assert_eq!(body["saml"]["allow_idp_initiated"], false);
    assert_eq!(body["saml"]["email_attribute"], Value::Null);
    assert_eq!(
        body["saml"]["idp_certificates"]
            .as_array()
            .expect("certs")
            .len(),
        1
    );
    assert_eq!(
        body["sp"],
        json!({
            "entity_id": format!("{PUBLIC_URL}/sso/saml/{id}/metadata"),
            "acs_url": format!("{PUBLIC_URL}/sso/saml/{id}/acs"),
            "metadata_url": format!("{PUBLIC_URL}/sso/saml/{id}/metadata"),
            "start_url": format!("{PUBLIC_URL}/sso/connections/{id}/start"),
        })
    );

    // Certificates that are not X.509 are refused with the field.
    for bad in [
        "not a certificate",
        "bm90IGEgY2VydA==",
        "-----BEGIN CERTIFICATE-----\nMIIBIjANBgkqhkiG9w0BAQEFAAOCAQ8AMIIBCgKCAQEA\n-----END CERTIFICATE-----",
    ] {
        let (status, body, _) = call(
            &router,
            Method::POST,
            CONNECTIONS,
            &[("cookie", OWNER)],
            Some(&json!({
                "kind": "saml",
                "name": "Bad",
                "saml": {
                    "idp_entity_id": "https://idp.example.test/saml/metadata",
                    "idp_sso_url": "https://idp.example.test/saml/sso",
                    "idp_certificates": [bad],
                },
            })),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}");
        assert_eq!(body["param"], "saml.idp_certificates");
        assert!(
            body["message"]
                .as_str()
                .unwrap_or_default()
                .starts_with("saml.idp_certificates[0]"),
            "{body}"
        );
    }

    // SP metadata is served for the IdP administrator.
    let (status, xml, headers) = call(
        &router,
        Method::GET,
        &format!("/sso/saml/{id}/metadata"),
        &[],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        headers["content-type"]
            .to_str()
            .unwrap_or_default()
            .starts_with("application/samlmetadata+xml")
    );
    let xml = xml.as_str().expect("XML body");
    assert!(xml.contains(&format!("entityID=\"{PUBLIC_URL}/sso/saml/{id}/metadata\"")));
    assert!(xml.contains(&format!("Location=\"{PUBLIC_URL}/sso/saml/{id}/acs\"")));

    assert!(xml.contains("WantAssertionsSigned=\"true\""));
}

const SAML_IDP: &str = "https://idp.example.test/saml/metadata";

async fn create_saml(router: &axum::Router, allow_idp_initiated: bool) -> String {
    let (status, body, _) = call(
        router,
        Method::POST,
        CONNECTIONS,
        &[("cookie", OWNER)],
        Some(&json!({
            "kind": "saml",
            "name": "Test IdP",
            "enabled": true,
            "saml": {
                "idp_entity_id": SAML_IDP,
                "idp_sso_url": "https://idp.example.test/saml/sso",
                "idp_certificates": [saml_idp::certificate(saml_idp::idp_key())],
                "allow_idp_initiated": allow_idp_initiated,
            },
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    body["id"].as_str().expect("connection id").to_owned()
}

/// Posts a SAML response to the assertion consumer like the IdP's auto-submitted form.
async fn post_acs(
    router: &axum::Router,
    id: &str,
    xml: &str,
    relay_state: Option<&str>,
    cookie: Option<&str>,
) -> (StatusCode, http::HeaderMap) {
    use base64::Engine as _;
    let encoded = base64::engine::general_purpose::STANDARD.encode(xml.as_bytes());
    let mut form = url::form_urlencoded::Serializer::new(String::new());
    form.append_pair("SAMLResponse", &encoded);
    if let Some(relay_state) = relay_state {
        form.append_pair("RelayState", relay_state);
    }
    let headers: Vec<(&str, &str)> = cookie
        .map(|cookie| vec![("cookie", cookie)])
        .unwrap_or_default();
    let (status, _, headers) = ee_common::raw_call(
        router,
        Method::POST,
        &format!("/sso/saml/{id}/acs"),
        &headers,
        Some(form.finish().into_bytes()),
    )
    .await;
    (status, headers)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn saml_sign_in_verifies_the_assertion_and_is_single_use() {
    let (_database, url) = database(SEED).await;
    let transport = Arc::new(FakeTransport::new());
    let router = app(state(&url, transport));
    let client = fr_db::connect(&url).await.expect("connection");
    let id = create_saml(&router, false).await;
    let urls = fr_ee::sso::saml_config::saml_urls(PUBLIC_URL, &id);

    // ---- Start: a deflated AuthnRequest for the IdP, its id bound to this browser ------------
    let (bind, location) = start(
        &router,
        &format!("/sso/connections/{id}/start?next=%2Fprojects"),
    )
    .await;
    assert!(
        location.starts_with("https://idp.example.test/saml/sso?SAMLRequest="),
        "{location}"
    );
    let request_id: String = client
        .query_one(
            "select id from ee_sso_requests where connection_id = $1",
            &[&id],
        )
        .await
        .expect("stored request")
        .get(0);
    assert_eq!(bind, format!("fr_sso={request_id}"));
    let shape = saml_idp::Shape {
        response_irt: Some(request_id.clone()),
        subject_irt: Some(request_id.clone()),
        assertion_id: "_assertion_sp_1".to_owned(),
        ..saml_idp::Shape::new(&urls, SAML_IDP, now().timestamp_millis())
    };
    let response = saml_idp::signed_response(&shape);

    // An answer in another browser is refused before it is checked, and leaves the request.
    let (status, headers) = post_acs(&router, &id, &response, None, None).await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    assert_eq!(redirect_target(&headers), "/login?sso_error=other_browser");
    assert!(last_failure(&client, ORG).await.contains("another browser"));

    // A tampered response is refused (the request id is still bound, so the check runs).
    let tampered = response.replace("olivia@acme.test", "owner@acme.test");
    let (_, headers) = post_acs(&router, &id, &tampered, None, Some(&bind)).await;
    assert_eq!(redirect_target(&headers), "/login?sso_error=failed");
    assert!(
        last_failure(&client, ORG).await.contains("signature"),
        "{}",
        last_failure(&client, ORG).await
    );

    // ---- The browser that started the sign-in gets in ---------------------------------------
    let (status, headers) = post_acs(&router, &id, &response, None, Some(&bind)).await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    assert_eq!(redirect_target(&headers), "/projects");
    let session = headers
        .get_all("set-cookie")
        .iter()
        .filter_map(|value| value.to_str().ok())
        .find(|value| value.starts_with("fr_session="))
        .expect("session cookie")
        .split(';')
        .next()
        .expect("cookie pair")
        .to_owned();
    let (status, me) = get(&router, "/auth/me", Some(&session)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(me["user"]["email"], "olivia@acme.test");
    let user = client
        .query_one(
            "select id, name from users where email = $1",
            &[&"olivia@acme.test"],
        )
        .await
        .expect("account");
    assert_eq!(
        user.get::<_, Option<String>>("name").as_deref(),
        Some("Olivia Martin")
    );
    let user_id: String = user.get("id");
    let member = client
        .query_one(
            "select source, sso_groups from ee_org_members where org_id = $1 and user_id = $2",
            &[&ORG, &user_id],
        )
        .await
        .expect("membership");
    assert_eq!(member.get::<_, String>("source"), "sso");
    assert_eq!(
        member.get::<_, Vec<String>>("sso_groups"),
        vec!["admins", "billing"]
    );
    let data: Value = client
        .query_one(
            "select data from ee_org_audit_logs where action = 'sso_sign_in' limit 1",
            &[],
        )
        .await
        .expect("sign-in audit")
        .get("data");
    assert_eq!(data["kind"], "saml");
    assert_eq!(data["assertion_id"], "_assertion_sp_1");
    assert_eq!(data["idp_initiated"], false);
    assert_eq!(
        count(
            &client,
            "select count(*) from ee_saml_assertions where connection_id = $1",
            &[&id],
        )
        .await,
        1
    );

    // The same response again: the request was used up.
    let (_, headers) = post_acs(&router, &id, &response, None, Some(&bind)).await;
    assert_eq!(redirect_target(&headers), "/login?sso_error=failed");
    assert!(
        last_failure(&client, ORG)
            .await
            .contains("InResponseTo does not match")
    );

    // ---- IdP-initiated ----------------------------------------------------------------------
    let unsolicited = saml_idp::Shape {
        response_irt: None,
        subject_irt: None,
        assertion_id: "_assertion_idp_1".to_owned(),
        ..saml_idp::Shape::new(&urls, SAML_IDP, now().timestamp_millis())
    };
    let unsolicited_response = saml_idp::signed_response(&unsolicited);
    let (_, headers) = post_acs(&router, &id, &unsolicited_response, Some("/apps"), None).await;
    assert_eq!(redirect_target(&headers), "/login?sso_error=failed");
    assert!(
        last_failure(&client, ORG)
            .await
            .contains("IdP-initiated sign-in is turned off")
    );

    let open = create_saml(&router, true).await;
    let open_urls = fr_ee::sso::saml_config::saml_urls(PUBLIC_URL, &open);
    let unsolicited = saml_idp::Shape {
        response_irt: None,
        subject_irt: None,
        assertion_id: "_assertion_idp_2".to_owned(),
        ..saml_idp::Shape::new(&open_urls, SAML_IDP, now().timestamp_millis())
    };
    let unsolicited_response = saml_idp::signed_response(&unsolicited);
    let (status, headers) =
        post_acs(&router, &open, &unsolicited_response, Some("/apps"), None).await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    assert_eq!(redirect_target(&headers), "/apps");
    // A replayed assertion is refused, even with IdP-initiated sign-in allowed.
    let (_, headers) = post_acs(&router, &open, &unsolicited_response, Some("/apps"), None).await;
    assert_eq!(redirect_target(&headers), "/login?sso_error=failed");
    assert!(
        last_failure(&client, ORG)
            .await
            .contains("already used (replay)")
    );
    // A RelayState pointing off the dashboard falls back to its root.
    let other = saml_idp::Shape {
        assertion_id: "_assertion_idp_3".to_owned(),
        ..unsolicited
    };
    let (_, headers) = post_acs(
        &router,
        &open,
        &saml_idp::signed_response(&other),
        Some("https://evil.example/"),
        None,
    )
    .await;
    assert_eq!(redirect_target(&headers), "/");

    // A POST without SAMLResponse is refused.
    let (status, _, headers) = ee_common::raw_call(
        &router,
        Method::POST,
        &format!("/sso/saml/{open}/acs"),
        &[],
        Some(b"RelayState=%2F".to_vec()),
    )
    .await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    assert_eq!(redirect_target(&headers), "/login?sso_error=failed");
    assert!(last_failure(&client, ORG).await.contains("no SAMLResponse"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn public_routes_report_unknown_and_disabled_connections() {
    let (_database, url) = database(SEED).await;
    let transport = Arc::new(FakeTransport::new());
    let router = app(state(&url, transport));

    // An address nobody verified does not set up SSO.
    let (status, _, headers) = call(
        &router,
        Method::GET,
        "/sso/start?email=nobody%40unknown.test",
        &[],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    assert_eq!(redirect_target(&headers), "/login?sso_error=not_set_up");

    // Unknown connections and callbacks answer as failures, never with a session.
    let (status, _, headers) = call(
        &router,
        Method::GET,
        "/sso/connections/ssoc_nope/start",
        &[],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    assert_eq!(redirect_target(&headers), "/login?sso_error=not_set_up");
    let (status, _, headers) = call(
        &router,
        Method::GET,
        "/sso/oidc/ssoc_nope/callback?code=x&state=y",
        &[],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    assert_eq!(redirect_target(&headers), "/login?sso_error=failed");

    // A disabled connection does not start a sign-in.
    let (_, created, _) = call(
        &router,
        Method::POST,
        CONNECTIONS,
        &[("cookie", OWNER)],
        Some(&json!({
            "kind": "oidc",
            "name": "Off",
            "enabled": false,
            "oidc": { "issuer": ISSUER, "client_id": CLIENT_ID },
        })),
    )
    .await;
    let id = created["id"].as_str().expect("id");
    let (status, _, headers) = call(
        &router,
        Method::GET,
        &format!("/sso/connections/{id}/start"),
        &[],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    assert_eq!(redirect_target(&headers), "/login?sso_error=connection_off");

    // The lookup validates its body.
    let (status, body, _) = call(&router, Method::POST, "/sso/lookup", &[], Some(&json!({}))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["param"], "email");
    assert_eq!(body["message"], "email: Required");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_plan_and_the_licence_gate_the_routes() {
    let (_database, url) = database(SEED).await;
    // Cloud: the organization's plan decides; without one, managing SSO is a 403 naming Pro.
    let cloud = fr_api::router_with_state(
        ee_common::state_at(&url, Arc::new(FakeTransport::new()), now())
            .with_edition(fr_api::Edition::Cloud)
            .with_enterprise(Some(fr_api::EeConfig::cloud(fr_ee::plans::default_plans()))),
    );
    let (status, body) = get(&cloud, CONNECTIONS, Some(OWNER)).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["type"], "authorization_error");
    assert_eq!(
        body["message"],
        "Single sign-on is part of Pro, which costs $0 until your apps make $10,000 a month. \
         Start Pro in Billing."
    );
    // Deleting stays possible after a downgrade (the dashboard can clean up).
    let (status, _) = get(&cloud, DOMAINS, Some(OWNER)).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _, _) = call(
        &cloud,
        Method::DELETE,
        &format!("{CONNECTIONS}/ssoc_nope"),
        &[("cookie", OWNER)],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // A self-hosted licence without `sso` does not mount the routes at all.
    let licensed = fr_api::router_with_state(
        ee_common::state_at(&url, Arc::new(FakeTransport::new()), now()).with_enterprise(Some(
            fr_api::EeConfig::licensed(vec!["organizations".to_owned()]),
        )),
    );
    let (status, _) = get(&licensed, CONNECTIONS, Some(OWNER)).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn connection_routes_need_a_session_an_admin_and_the_organization() {
    let (_database, url) = database(SEED).await;
    let transport = Arc::new(FakeTransport::new());
    let router = app(state(&url, transport));

    // Signed out.
    let (status, body) = get(&router, CONNECTIONS, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(
        body,
        error_body(
            "authentication_error",
            "Not signed in.",
            StatusCode::UNAUTHORIZED
        )
    );

    // Another organization answers 404 so ids cannot be probed; a member answers 403.
    let (status, body) = get(
        &router,
        "/v2/organizations/org_sso_other/sso/connections",
        Some(OWNER),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(
        body,
        error_body(
            "resource_missing",
            "Organization not found.",
            StatusCode::NOT_FOUND
        )
    );
    let (status, body) = get(&router, CONNECTIONS, Some(MIA)).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(
        body,
        error_body(
            "authorization_error",
            "Only organization owners and admins can do this.",
            StatusCode::FORBIDDEN
        )
    );

    // Writes must come from the dashboard's own origin.
    let (status, body, _) = call(
        &router,
        Method::POST,
        CONNECTIONS,
        &[("cookie", OWNER), ("sec-fetch-site", "same-site")],
        Some(&oidc_body()),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(
        body,
        error_body(
            "authorization_error",
            "Dashboard requests must come from the dashboard.",
            StatusCode::FORBIDDEN
        )
    );

    // And an admin (not only an owner) may manage them.
    let (status, _, _) = call(
        &router,
        Method::POST,
        CONNECTIONS,
        &[("cookie", ADA)],
        Some(&oidc_body()),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
}
