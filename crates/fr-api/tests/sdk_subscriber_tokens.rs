//! Subscriber tokens on the SDK surface (`services/auth.ts` `resolveKey`, `routes/sdk.ts`
//! `pinSubscriber`, `subscriberOf` and the IAM paths).
//!
//! Opens a temp SQLite file with the generated schema, seeds one project (a Test Store app, an App
//! Store app, a secret key, a product with an entitlement, a current offering and two in-app
//! currencies), issues tokens through `POST /v2/projects/{id}/apps/{id}/authenticate`, then calls
//! the full axum router with `tower::ServiceExt::oneshot`. Mirrors `packages/contract/test/
//! v2-remaining.test.ts` ("subscriber tokens (authenticate)") and the access-token reads of
//! `apps/server/test/identity-auth.test.ts`:
//!
//! - the `/v1/customer/*` and `/rcbilling/v1/customer/*` paths answer for the token's app user id
//!   with the same bodies as `/v1/subscribers/{id}`; a receipt for the token's own user is accepted;
//! - a token is pinned to its app user id and its hour: another user in the path or the body, an
//!   expired, unknown or revoked token are all 401 `7224`; an app key on an IAM path too; SDK events
//!   are kept for the token's own app user id only; a token is never a v2 key (403);
//! - the in-app currency spend: all or nothing, never below zero, once per `Idempotency-Key`;
//! - an Auth access token (a compact JWT) is resolved by hash like `frat_`, and a Customer Center
//!   ticket sent with a token is filed for the token's app user id.

use axum::Router;
use axum::body::Body;
use chrono::{DateTime, Duration, Utc};
use http::{Method, Request, StatusCode, header};
use serde_json::{Value, json};
use tower::ServiceExt;

use fr_api::AppState;
use fr_db::Client;
use fr_db::Executor;
use fr_test_support::{TestDb as TestDatabase, connect_ready};

const NOW: &str = "2026-09-01T12:00:00Z";
const NOW_MS: i64 = 1_788_264_000_000;
const PROJECT: &str = "proj_tok";
const SECRET: &str = "sk_tok_secret";
const TEST_KEY: &str = "test_tok_key";
const IOS_KEY: &str = "appl_tok_key";

fn ts(value: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(value)
        .unwrap_or_else(|error| panic!("{value}: {error}"))
        .with_timezone(&Utc)
}

const SEED: &str = r#"
insert into projects (id, name) values ('proj_tok', 'Subscriber tokens');
insert into apps (id, project_id, name, type, public_key, created_at)
  values ('app_test', 'proj_tok', 'Tokens Test Store', 'test_store', 'test_tok_key',
          '2026-01-01T00:00:00.000Z'),
         ('app_ios', 'proj_tok', 'Tokens iOS', 'app_store', 'appl_tok_key',
          '2026-01-02T00:00:00.000Z');
insert into products (id, project_id, app_id, store_identifier, type, display_name, duration,
                      test_store_price_micros, test_store_price_currency)
  values ('prod_monthly', 'proj_tok', 'app_test', 'pro_monthly', 'subscription', 'Monthly', 'P1M',
          9990000, 'USD');
insert into entitlements (id, project_id, lookup_key, display_name)
  values ('ent_pro', 'proj_tok', 'pro', 'Pro');
insert into entitlement_products (entitlement_id, product_id) values ('ent_pro', 'prod_monthly');
insert into offerings (id, project_id, lookup_key, display_name, is_current, state, created_at)
  values ('off_default', 'proj_tok', 'default', 'Default', 1, 'active', '2026-01-01T00:00:00.000Z');
insert into packages (id, offering_id, lookup_key, display_name, position, created_at)
  values ('pkg_monthly', 'off_default', '$rc_monthly', 'Monthly', 1, '2026-01-02T00:00:00.000Z');
insert into package_products (package_id, product_id, eligibility_criteria)
  values ('pkg_monthly', 'prod_monthly', 'all');
insert into virtual_currencies (project_id, code, name, state, created_at)
  values ('proj_tok', 'GLD', 'Gold', 'active', '2026-01-01T00:00:00.000Z'),
         ('proj_tok', 'GEM', 'Gems', 'active', '2026-01-02T00:00:00.000Z');
"#;

struct Fixture {
    database: TestDatabase,
    router: Router,
    client: Client,
}

impl Fixture {
    async fn start() -> Self {
        let database = TestDatabase::start(SEED).await;
        let client = connect_ready(&database.url()).await;
        client
            .execute(
                "insert into api_keys (id, project_id, name, hash, prefix, permissions) \
                 values ($1, $2, $3, $4, $5, $6)",
                &[
                    &"key_tok",
                    &PROJECT,
                    &"Tokens secret",
                    &fr_db::models::sha256_hex(SECRET),
                    &"sk_tok_",
                    &"[\"*\"]",
                ],
            )
            .await
            .expect("insert secret key");
        let router = Self::router_at(&database, ts(NOW));
        Self {
            database,
            router,
            client,
        }
    }

    fn router_at(database: &TestDatabase, now: DateTime<Utc>) -> Router {
        fr_api::router_with_state(AppState::with_clock(database.url(), now))
    }

    /// `POST /v2/projects/{id}/apps/{app}/authenticate`: a one-hour `frat_` token.
    async fn token_for(&self, app_user_id: &str, app: &str) -> String {
        let (status, body) = call(
            &self.router,
            Method::POST,
            &format!("/v2/projects/{PROJECT}/apps/{app}/authenticate"),
            Some(SECRET),
            &[],
            Some(json!({ "app_user_id": app_user_id })),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["object"], json!("authentication"));
        assert_eq!(body["expires_at"], json!(NOW_MS + 3_600_000));
        body["access_token"]
            .as_str()
            .expect("access_token")
            .to_owned()
    }
}

async fn call(
    router: &Router,
    method: Method,
    path: &str,
    key: Option<&str>,
    headers: &[(&str, &str)],
    body: Option<Value>,
) -> (StatusCode, Value) {
    let (status, _, body) = call_with_headers(router, method, path, key, headers, body).await;
    (status, body)
}

async fn call_with_headers(
    router: &Router,
    method: Method,
    path: &str,
    key: Option<&str>,
    headers: &[(&str, &str)],
    body: Option<Value>,
) -> (StatusCode, http::HeaderMap, Value) {
    let mut request = Request::builder().method(method).uri(path);
    if let Some(key) = key {
        request = request.header(header::AUTHORIZATION, format!("Bearer {key}"));
    }
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    let body = match body {
        Some(value) => {
            request = request.header(header::CONTENT_TYPE, "application/json");
            Body::from(value.to_string())
        }
        None => Body::empty(),
    };
    let response = router
        .clone()
        .oneshot(request.body(body).expect("request"))
        .await
        .expect("response");
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).into_owned()))
    };
    (status, headers, body)
}

async fn get(router: &Router, path: &str, key: &str) -> (StatusCode, Value) {
    call(router, Method::GET, path, Some(key), &[], None).await
}

async fn post(router: &Router, path: &str, key: &str, body: Value) -> (StatusCode, Value) {
    call(router, Method::POST, path, Some(key), &[], Some(body)).await
}

fn refused((status, body): (StatusCode, Value), what: &str) {
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{what}: {body}");
    assert_eq!(body["code"], json!(7224), "{what}: {body}");
}

/// A Test Store purchase of `pro_monthly` posted with `key`.
async fn buy(router: &Router, key: &str, user: &str, label: &str) -> (StatusCode, Value) {
    post(
        router,
        "/v1/receipts",
        key,
        json!({
            "app_user_id": user,
            "fetch_token": format!("test_{}_{label}", NOW_MS - 60_000),
            "product_id": "pro_monthly",
            "price": 9.99,
            "currency": "USD",
        }),
    )
    .await
}

/// The customer-info body without its request time, for comparing two answers.
fn without_request_date(mut body: Value) -> Value {
    body["request_date"] = json!(0);
    body["request_date_ms"] = json!(0);
    body
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_customer_paths_answer_for_the_tokens_app_user_id() {
    let fixture = Fixture::start().await;
    let router = &fixture.router;
    let (status, _) = buy(router, TEST_KEY, "token_user", "own-1").await;
    assert_eq!(status, StatusCode::OK);
    let token = fixture.token_for("token_user", "app_test").await;

    // Only the hash is stored.
    let row = fixture
        .client
        .query_one(
            "select hash, app_user_id from subscriber_tokens where app_user_id = $1",
            &[&"token_user"],
        )
        .await
        .expect("token row");
    assert_eq!(
        row.get::<_, String>("hash"),
        fr_db::models::sha256_hex(&token)
    );

    let (status, headers, via_token) =
        call_with_headers(router, Method::GET, "/v1/customer", Some(&token), &[], None).await;
    assert_eq!(status, StatusCode::OK, "{via_token}");
    assert!(headers.contains_key("x-revenuecat-request-time"));
    assert_eq!(
        via_token["subscriber"]["entitlements"]["pro"]["product_identifier"],
        json!("pro_monthly")
    );
    let (_, direct) = get(router, "/v1/subscribers/token_user", TEST_KEY).await;
    assert_eq!(
        without_request_date(via_token),
        without_request_date(direct)
    );

    let (status, offerings) = get(router, "/v1/customer/offerings", &token).await;
    assert_eq!(status, StatusCode::OK, "{offerings}");
    assert_eq!(offerings["current_offering_id"], json!("default"));

    let (status, body) = post(
        router,
        "/v1/customer/attributes",
        &token,
        json!({ "attributes": { "$email": { "value": "t@example.com", "updated_at_ms": NOW_MS } } }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, attributes) = get(router, "/v1/customer/attributes", &token).await;
    assert_eq!(status, StatusCode::OK, "{attributes}");
    assert_eq!(
        attributes["subscriber_attributes"]["$email"]["value"],
        json!("t@example.com")
    );
    // A token reads its own attributes on the subscriber path too; a public key still cannot.
    let (status, _) = get(router, "/v1/subscribers/token_user/attributes", &token).await;
    assert_eq!(status, StatusCode::OK);
    refused(
        get(router, "/v1/subscribers/token_user/attributes", IOS_KEY).await,
        "public key attributes",
    );

    let (status, currencies) = get(router, "/v1/customer/virtual_currencies", &token).await;
    assert_eq!(status, StatusCode::OK, "{currencies}");
    assert_eq!(currencies["virtual_currencies"]["GLD"]["balance"], json!(0));
    let (status, center) = get(router, "/v1/customer/customercenter", &token).await;
    assert_eq!(status, StatusCode::OK, "{center}");
    assert!(center.get("customer_center").is_some());
    let (status, products) = get(
        router,
        "/rcbilling/v1/customer/products?id=pro_monthly",
        &token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{products}");
    assert_eq!(
        products["product_details"][0]["identifier"],
        json!("pro_monthly")
    );
    for (method, path, expected) in [
        (Method::GET, "/v1/customer/health_report", None),
        (
            Method::POST,
            "/v1/customer/restore/eligibility",
            Some(json!({ "is_purchase_allowed_by_restore_behavior": true })),
        ),
        (
            Method::GET,
            "/rcbilling/v1/customer/offering_products",
            Some(json!({ "offerings": {} })),
        ),
        (
            Method::GET,
            "/v1/customer/ads/reward_verifications/TX-8",
            None,
        ),
    ] {
        let body = (method == Method::POST).then(|| json!({}));
        let (status, answer) = call(router, method, path, Some(&token), &[], body).await;
        assert_eq!(status, StatusCode::OK, "{path}: {answer}");
        if let Some(expected) = expected {
            assert_eq!(answer, expected, "{path}");
        }
    }
    let (status, eligibility) = post(
        router,
        "/v1/customer/intro_eligibility",
        &token,
        json!({ "product_identifiers": ["pro_monthly"] }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{eligibility}");

    // A receipt for the token's own user is accepted.
    let (status, own) = buy(router, &token, "token_user", "own-2").await;
    assert_eq!(status, StatusCode::OK, "{own}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_token_is_pinned_to_its_app_user_id_and_its_hour() {
    let fixture = Fixture::start().await;
    let router = &fixture.router;
    let token = fixture.token_for("pinned", "app_ios").await;

    refused(
        get(router, "/v1/subscribers/someone_else", &token).await,
        "path",
    );
    refused(
        get(router, "/v1/subscribers/someone_else/offerings", &token).await,
        "offerings path",
    );
    refused(
        post(
            router,
            "/v1/receipts",
            &token,
            json!({ "app_user_id": "someone_else", "fetch_token": "x" }),
        )
        .await,
        "receipt body",
    );
    refused(
        post(
            router,
            "/v1/subscribers/identify",
            &token,
            json!({ "app_user_id": "someone_else", "new_app_user_id": "z" }),
        )
        .await,
        "identify app_user_id",
    );
    // logIn and alias would answer for, or merge into, the customer named by new_app_user_id.
    let (status, _) = get(router, "/v1/subscribers/someone_else", IOS_KEY).await;
    assert_eq!(status, StatusCode::CREATED);
    refused(
        post(
            router,
            "/v1/subscribers/identify",
            &token,
            json!({ "app_user_id": "pinned", "new_app_user_id": "someone_else" }),
        )
        .await,
        "identify new_app_user_id",
    );
    refused(
        post(
            router,
            "/v1/subscribers/pinned/alias",
            &token,
            json!({ "new_app_user_id": "someone_else" }),
        )
        .await,
        "alias",
    );
    refused(
        post(
            router,
            "/v1/offers",
            &token,
            json!({
                "app_user_id": "someone_else",
                "generate_offers": [{ "product_id": "pro_monthly", "offer_id": "o" }],
            }),
        )
        .await,
        "offers",
    );
    // App user ids that look like the user-less paths are still other users.
    for other in ["identify", "redeem_purchase", "support"] {
        refused(
            get(router, &format!("/v1/subscribers/{other}"), &token).await,
            other,
        );
    }
    refused(
        get(router, "/v1/customercenter/support", &token).await,
        "customer center",
    );
    // Ids are compared after the same decoding the routes apply.
    refused(
        get(router, "/v1/subscribers/someone%255Felse", &token).await,
        "double encoded",
    );
    let (status, body) = get(router, "/v1/subscribers/pinned", &token).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, _) = get(router, "/v1/subscribers/pin%256Eed", &token).await;
    assert_eq!(status, StatusCode::OK, "the same user, double encoded");

    // SDK events are recorded for the token's own app user id only.
    let event = |id: &str, user: &str| {
        json!({
            "id": id, "app_user_id": user, "type": "paywall_impression",
            "timestamp": NOW_MS, "version": 1, "session_id": "s", "paywall_id": "p",
            "offering_id": "default",
        })
    };
    let (status, _) = post(
        router,
        "/v1/events",
        &token,
        json!({ "events": [event("E1", "pinned"), event("E2", "someone_else"), null] }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let rows = fixture
        .client
        .query("select id, app_user_id from sdk_events order by id", &[])
        .await
        .expect("events");
    let rows: Vec<(String, String)> = rows
        .iter()
        .map(|row| (row.get("id"), row.get("app_user_id")))
        .collect();
    assert_eq!(rows, [("E1".to_owned(), "pinned".to_owned())]);

    // The app's own key has no subscriber to speak for.
    refused(get(router, "/v1/customer", IOS_KEY).await, "app key");
    refused(
        post(
            router,
            "/v1/customer/virtual_currencies/spend",
            IOS_KEY,
            json!({}),
        )
        .await,
        "app key spend",
    );
    // An hour later the token has expired; an unknown token is refused the same way.
    let later = Fixture::router_at(
        &fixture.database,
        ts(NOW) + Duration::milliseconds(3_600_001),
    );
    let (status, body) = get(&later, "/v1/customer", &token).await;
    refused((status, body.clone()), "expired");
    assert_eq!(
        body["message"],
        json!("The access token has expired. Ask your server for a new one.")
    );
    let just_in_time = Fixture::router_at(&fixture.database, ts(NOW) + Duration::minutes(59));
    assert_eq!(
        get(&just_in_time, "/v1/customer", &token).await.0,
        StatusCode::OK
    );
    let (status, body) = get(router, "/v1/customer", "frat_unknown").await;
    refused((status, body.clone()), "unknown");
    assert_eq!(
        body["message"],
        json!("The access token is not valid. Sign in again.")
    );
    // A token is never a v2 key, and an unknown one is not a key at all.
    let (status, body) = get(router, &format!("/v2/projects/{PROJECT}/apps"), &token).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    let (status, _) = get(
        router,
        &format!("/v2/projects/{PROJECT}/apps"),
        "frat_unknown",
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    // Other keys are unchanged: an unknown app key is 7225.
    let (status, body) = get(router, "/v1/customer", "appl_unknown").await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body["code"], json!(7225));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_token_is_revoked_when_its_customer_is_deleted() {
    let fixture = Fixture::start().await;
    let router = &fixture.router;
    let (status, _) = get(router, "/v1/subscribers/leaver", IOS_KEY).await;
    assert_eq!(status, StatusCode::CREATED);
    let token = fixture.token_for("leaver", "app_ios").await;
    assert_eq!(get(router, "/v1/customer", &token).await.0, StatusCode::OK);
    let (status, body) = call(
        router,
        Method::DELETE,
        &format!("/v2/projects/{PROJECT}/customers/leaver"),
        Some(SECRET),
        &[],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    refused(get(router, "/v1/customer", &token).await, "revoked");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_spend_is_all_or_nothing_never_below_zero_and_once_per_key() {
    let fixture = Fixture::start().await;
    let router = &fixture.router;
    let (status, _) = get(router, "/v1/subscribers/spender", IOS_KEY).await;
    assert_eq!(status, StatusCode::CREATED);
    fixture
        .client
        .batch_execute(
            "insert into virtual_currency_balances (customer_id, code, balance) \
             select a.customer_id, 'GLD', 10 from customer_aliases a where a.app_user_id = 'spender'; \
             insert into virtual_currency_balances (customer_id, code, balance) \
             select a.customer_id, 'GEM', 1 from customer_aliases a where a.app_user_id = 'spender';",
        )
        .await
        .expect("balances");
    let token = fixture.token_for("spender", "app_ios").await;
    let spend = |body: Value, key: Option<&'static str>| {
        let token = token.clone();
        async move {
            let headers: Vec<(&str, &str)> = key
                .map(|key| vec![("idempotency-key", key)])
                .unwrap_or_default();
            call(
                router,
                Method::POST,
                "/v1/customer/virtual_currencies/spend",
                Some(&token),
                &headers,
                Some(body),
            )
            .await
        }
    };

    let (status, ok) = spend(
        json!({ "adjustments": { "GLD": 4 }, "reference": "sword" }),
        Some("k1"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{ok}");
    assert_eq!(
        ok["virtual_currencies"]["GLD"],
        json!({ "balance": 6, "code": "GLD", "name": "Gold", "description": null })
    );
    let (_, again) = spend(
        json!({ "adjustments": { "GLD": 4 }, "reference": "sword" }),
        Some("k1"),
    )
    .await;
    assert_eq!(again["virtual_currencies"]["GLD"]["balance"], json!(6));

    let (status, too_much) =
        spend(json!({ "adjustments": { "GLD": 1, "GEM": 2 } }), Some("k2")).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{too_much}");
    assert_eq!(too_much["code"], json!(7000));
    assert_eq!(
        too_much["message"],
        json!("Balance of GEM is 1; spending 2 would take it below zero.")
    );
    let (_, balances) = get(router, "/v1/customer/virtual_currencies", &token).await;
    assert_eq!(balances["virtual_currencies"]["GLD"]["balance"], json!(6));
    assert_eq!(balances["virtual_currencies"]["GEM"]["balance"], json!(1));
    for bad in [
        json!({}),
        json!({ "adjustments": { "GLD": 0 } }),
        json!({ "adjustments": { "GLD": -1 } }),
        json!({ "adjustments": { "GLD": 1.5 } }),
        json!({ "adjustments": { "NOPE": 1 } }),
        json!({ "adjustments": { "GLD": 2_147_483_648_i64 } }),
    ] {
        let (status, body) = spend(bad.clone(), None).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}: {body}");
        assert_eq!(body["code"], json!(7226), "{bad}");
    }
    let ledger = fixture
        .client
        .query(
            "select code, amount, reference from virtual_currency_transactions \
             where source = 'sdk' order by created_at, id",
            &[],
        )
        .await
        .expect("ledger");
    let ledger: Vec<(String, i64, Option<String>)> = ledger
        .iter()
        .map(|row| (row.get("code"), row.get("amount"), row.get("reference")))
        .collect();
    assert_eq!(ledger, [("GLD".to_owned(), -4, Some("sword".to_owned()))]);
    // 6 gold buys exactly three spends of 2.
    let mut statuses = Vec::new();
    for _ in 0..6 {
        statuses.push(spend(json!({ "adjustments": { "GLD": 2 } }), None).await.0);
    }
    assert_eq!(
        statuses,
        [
            StatusCode::OK,
            StatusCode::OK,
            StatusCode::OK,
            StatusCode::UNPROCESSABLE_ENTITY,
            StatusCode::UNPROCESSABLE_ENTITY,
            StatusCode::UNPROCESSABLE_ENTITY,
        ]
    );
    let (_, after) = get(router, "/v1/customer/virtual_currencies", &token).await;
    assert_eq!(after["virtual_currencies"]["GLD"]["balance"], json!(0));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn auth_access_tokens_resolve_by_hash_and_tickets_are_filed_for_the_token_user() {
    let fixture = Fixture::start().await;
    let router = &fixture.router;
    // An Auth sign-in access token is a compact JWT; only its hash is looked up.
    let jwt = "eyJhbGciOiJFZERTQSJ9.eyJzdWIiOiJ1aWRfYWxpY2UifQ.c2lnbmF0dXJl";
    fixture
        .client
        .execute(
            "insert into subscriber_tokens (hash, project_id, app_id, app_user_id, expires_at) \
             values ($1, $2, $3, $4, $5)",
            &[
                &fr_db::models::sha256_hex(jwt),
                &PROJECT,
                &"app_ios",
                &"uid_alice",
                &(ts(NOW) + Duration::hours(1)),
            ],
        )
        .await
        .expect("insert access token");
    let (status, info) = get(router, "/v1/customer", jwt).await;
    assert_eq!(status, StatusCode::CREATED, "{info}");
    assert_eq!(
        info["subscriber"]["original_app_user_id"],
        json!("uid_alice")
    );
    refused(
        get(router, "/v1/subscribers/uid_bob", jwt).await,
        "another user",
    );
    // An unknown JWT is an invalid token, never an app key.
    refused(
        get(
            router,
            "/v1/subscribers/uid_alice",
            "eyJhbGciOiJFZERTQSJ9.eyJzdWIiOiJ4In0.c2ln",
        )
        .await,
        "unknown JWT",
    );

    // A ticket sent with a token is filed for the token's app user id, whatever the body says.
    let (status, ticket) = post(
        router,
        "/v1/customer/customercenter/support/create-ticket",
        jwt,
        json!({
            "app_user_id": "uid_mallory",
            "customer_email": "alice@example.com",
            "issue_description": "Charged twice",
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{ticket}");
    let users: Vec<String> = fixture
        .client
        .query("select app_user_id from support_tickets", &[])
        .await
        .expect("tickets")
        .iter()
        .map(|row| row.get("app_user_id"))
        .collect();
    assert!(
        !users.is_empty() && users.iter().all(|user| user == "uid_alice"),
        "{users:?} ({ticket})"
    );
}
