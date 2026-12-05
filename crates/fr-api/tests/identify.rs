//! `POST /v1/subscribers/identify` and `POST /v1/subscribers/{app_user_id}/alias` against a real
//! database.
//!
//! It opens a temp SQLite file with the generated schema, seeds named customers, an anonymous
//! customer with purchases/attributes/currency, and a merge target, then calls the axum router with
//! `tower::ServiceExt::oneshot` exactly like the Worker adapter will.
//!
//! What it proves:
//! - an anonymous login keeps the anonymous customer and answers 201 with its canonical
//!   `original_app_user_id`, its subscription and its old `last_seen` (the touch happens after the
//!   body is built, and still advances the row);
//! - logging into an existing named customer answers 200 after merging the anonymous customer:
//!   aliases, subscriptions, transactions, events, sdk events, activity days, tickets, attributes
//!   and in-app currency move, duplicate grants count once, and the anonymous row is deleted;
//! - the Android alias call answers `{}` 200, adds the alias and does not touch `last_seen`;
//! - an old non-anonymous id neither aliases nor merges: the new id becomes a fresh customer;
//! - missing, empty, too long and non-string ids are the exact 400 body (code 7220), invalid JSON
//!   falls back to an empty body (400), a JSON `null` body is the 500 body (code 7110), and an
//!   unknown key is the exact 401 body (code 7225);
//! - identify never returns `subscriber_attributes`, secret key or not, like the TypeScript route.

use axum::Router;
use axum::body::Body;
use chrono::{DateTime, Utc};
use http::{HeaderMap, Method, Request, StatusCode, header};
use serde_json::{Value, json};
use tower::ServiceExt;

use fr_api::AppState;
use fr_db::Client;
use fr_db::Executor;

use fr_test_support::{TestDb as TestDatabase, connect_ready};

const ANON: &str = "$RCAnonymousID:0123456789abcdef0123456789abcdef";
const ANON2: &str = "$RCAnonymousID:fedcba9876543210fedcba9876543210";
const ANON3: &str = "$RCAnonymousID:33333333333333333333333333333333";

fn ts(value: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(value)
        .unwrap_or_else(|error| panic!("{value}: {error}"))
        .with_timezone(&Utc)
}

/// One project, a Test Store app, a secret key, a named customer, three anonymous customers, a
/// subscription, attributes, a support ticket, an event and in-app currency.
async fn seed(client: &Client) {
    client
        .execute(
            "insert into projects (id, name) values ($1, $2)",
            &[&"proj_identify", &"Identity slice"],
        )
        .await
        .expect("insert project");
    client
        .execute(
            "insert into apps (id, project_id, name, type, public_key) values ($1, $2, $3, $4, $5)",
            &[
                &"app_test",
                &"proj_identify",
                &"Identity Test Store",
                &"test_store",
                &"test_identify_key",
            ],
        )
        .await
        .expect("insert app");
    client
        .execute(
            "insert into api_keys (id, project_id, name, hash, prefix) values ($1, $2, $3, $4, $5)",
            &[
                &"key_identify",
                &"proj_identify",
                &"Identity secret",
                &fr_db::models::sha256_hex("sk_identify_secret"),
                &"sk_identify_",
            ],
        )
        .await
        .expect("insert secret key");

    for (id, app_user_id, first, last) in [
        (
            "cus_existing",
            "existing_user",
            "2025-12-01T10:00:00Z",
            "2025-12-02T10:00:00Z",
        ),
        (
            "cus_anon",
            ANON,
            "2026-01-01T10:00:00Z",
            "2026-01-02T10:00:00Z",
        ),
        (
            "cus_anon2",
            ANON2,
            "2026-01-03T10:00:00Z",
            "2026-01-04T10:00:00Z",
        ),
        (
            "cus_anon3",
            ANON3,
            "2026-01-05T10:00:00Z",
            "2026-01-06T10:00:00Z",
        ),
    ] {
        client
            .execute(
                "insert into customers (id, project_id, original_app_user_id, first_seen, last_seen) \
                 values ($1, $2, $3, $4, $5)",
                &[&id, &"proj_identify", &app_user_id, &ts(first), &ts(last)],
            )
            .await
            .expect("insert customer");
        client
            .execute(
                "insert into customer_aliases (project_id, app_user_id, customer_id) values ($1, $2, $3)",
                &[&"proj_identify", &app_user_id, &id],
            )
            .await
            .expect("insert alias");
    }

    client
        .execute(
            "insert into products (id, project_id, app_id, store_identifier, type) \
             values ($1, $2, $3, $4, $5)",
            &[
                &"prod_pro",
                &"proj_identify",
                &"app_test",
                &"pro_monthly",
                &"subscription",
            ],
        )
        .await
        .expect("insert product");
    client
        .execute(
            "insert into entitlements (id, project_id, lookup_key, display_name) \
             values ($1, $2, $3, $4)",
            &[&"ent_pro", &"proj_identify", &"pro", &"Pro"],
        )
        .await
        .expect("insert entitlement");
    client
        .execute(
            "insert into entitlement_products (entitlement_id, product_id) values ($1, $2)",
            &[&"ent_pro", &"prod_pro"],
        )
        .await
        .expect("insert entitlement product");
    client
        .execute(
            "insert into subscriptions (id, project_id, customer_id, app_id, store, store_key, \
             product_identifier, purchase_date, original_purchase_date, expires_date, period_type, \
             ownership_type) \
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12)",
            &[
                &"sub_anon",
                &"proj_identify",
                &"cus_anon",
                &"app_test",
                &"test_store",
                &"anon_sub",
                &"pro_monthly",
                &ts("2026-06-01T00:00:00Z"),
                &ts("2026-06-01T00:00:00Z"),
                &ts("2027-06-01T00:00:00Z"),
                &"normal",
                &"PURCHASED",
            ],
        )
        .await
        .expect("insert subscription");
    client
        .execute(
            "insert into subscriptions (id, project_id, customer_id, app_id, store, store_key, \
             product_identifier, purchase_date, original_purchase_date, expires_date, period_type, \
             ownership_type) \
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12)",
            &[
                &"sub_anon2",
                &"proj_identify",
                &"cus_anon2",
                &"app_test",
                &"test_store",
                &"anon2_sub",
                &"pro_monthly",
                &ts("2026-07-01T00:00:00Z"),
                &ts("2026-07-01T00:00:00Z"),
                &ts("2027-07-01T00:00:00Z"),
                &"normal",
                &"PURCHASED",
            ],
        )
        .await
        .expect("insert anonymous subscription");

    for (customer, key, value) in [
        ("cus_existing", "team", "existing"),
        ("cus_anon2", "team", "anon2"),
        ("cus_anon2", "$email", "anon2@example.com"),
    ] {
        client
            .execute(
                "insert into customer_attributes (customer_id, key, value, updated_at_ms) \
                 values ($1, $2, $3, $4)",
                &[&customer, &key, &value, &1_767_225_600_000_i64],
            )
            .await
            .expect("insert attribute");
    }

    client
        .execute(
            "insert into support_tickets (id, project_id, app_id, customer_id, app_user_id, \
             customer_email, description) values ($1, $2, $3, $4, $5, $6, $7)",
            &[
                &"tkt_anon2",
                &"proj_identify",
                &"app_test",
                &"cus_anon2",
                &ANON2,
                &"anon2@example.com",
                &"Where are my coins?",
            ],
        )
        .await
        .expect("insert support ticket");
    client
        .execute(
            "insert into transactions (id, project_id, customer_id, app_id, store, \
             store_transaction_id, product_identifier, kind, purchased_at) \
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
            &[
                &"txn_anon2",
                &"proj_identify",
                &"cus_anon2",
                &"app_test",
                &"test_store",
                &"store_txn_anon2",
                &"pro_monthly",
                &"purchase",
                &ts("2026-07-01T00:00:00Z"),
            ],
        )
        .await
        .expect("insert transaction");
    client
        .execute(
            "insert into events (id, project_id, customer_id, type, environment, payload, \
             event_timestamp_ms) values ($1, $2, $3, $4, $5, $6, $7)",
            &[
                &"evt_anon2",
                &"proj_identify",
                &"cus_anon2",
                &"INITIAL_PURCHASE",
                &"SANDBOX",
                &json!({ "event": { "id": "evt_anon2" } }),
                &1_782_864_000_000_i64,
            ],
        )
        .await
        .expect("insert event");
    client
        .execute(
            "insert into sdk_events (project_id, id, customer_id, type, occurred_at, payload) \
             values ($1, $2, $3, $4, $5, $6)",
            &[
                &"proj_identify",
                &"sdk_evt_anon2",
                &"cus_anon2",
                &"paywall_impression",
                &ts("2026-07-01T00:00:00Z"),
                &json!({ "id": "sdk_evt_anon2" }),
            ],
        )
        .await
        .expect("insert sdk event");
    client
        .execute(
            "insert into customer_activity (project_id, customer_id, day) values ($1, $2, $3)",
            &[&"proj_identify", &"cus_anon2", &"2026-07-01"],
        )
        .await
        .expect("insert activity day");

    // Existing customer: GLD 100, one ledger row with the grant key both customers share.
    client
        .execute(
            "insert into virtual_currency_balances (customer_id, code, balance) values ($1, $2, $3)",
            &[&"cus_existing", &"GLD", &100_i32],
        )
        .await
        .expect("insert existing balance");
    client
        .execute(
            "insert into virtual_currency_transactions (id, project_id, customer_id, code, amount, \
             source, source_key) values ($1, $2, $3, $4, $5, $6, $7)",
            &[
                &"vct_existing",
                &"proj_identify",
                &"cus_existing",
                &"GLD",
                &100_i32,
                &"api",
                &"grant-tx-1",
            ],
        )
        .await
        .expect("insert existing ledger row");
    // Anonymous customer: GLD 105 = the same 100 grant (same source key) plus 5 earned.
    client
        .execute(
            "insert into virtual_currency_balances (customer_id, code, balance) values ($1, $2, $3)",
            &[&"cus_anon2", &"GLD", &105_i32],
        )
        .await
        .expect("insert anonymous balance");
    for (id, amount, source_key) in [
        ("vct_anon2_dup", 100_i32, Some("grant-tx-1")),
        ("vct_anon2_new", 5_i32, None),
    ] {
        client
            .execute(
                "insert into virtual_currency_transactions (id, project_id, customer_id, code, \
                 amount, source, source_key) values ($1, $2, $3, $4, $5, $6, $7)",
                &[
                    &id,
                    &"proj_identify",
                    &"cus_anon2",
                    &"GLD",
                    &amount,
                    &"api",
                    &source_key,
                ],
            )
            .await
            .expect("insert anonymous ledger row");
    }
}

/// POST a JSON value (a raw string when `raw`) and return status, headers and the JSON body.
async fn post(
    router: &Router,
    path: &str,
    authorization: Option<&str>,
    body: Option<&str>,
) -> (StatusCode, HeaderMap, Value) {
    let mut request = Request::builder().method(Method::POST).uri(path);
    if let Some(value) = authorization {
        request = request.header(header::AUTHORIZATION, value);
    }
    if body.is_some() {
        request = request.header(header::CONTENT_TYPE, "application/json");
    }
    let response = router
        .clone()
        .oneshot(
            request
                .body(Body::from(body.unwrap_or("").to_owned()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
        .await
        .unwrap();
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).expect("JSON body")
    };
    (status, headers, body)
}

fn invalid_app_user_id() -> Value {
    json!({ "code": 7220, "message": "Invalid app_user_id." })
}

async fn aliases(client: &Client, customer_id: &str) -> Vec<String> {
    let mut aliases = fr_db::models::aliases_of(client, customer_id)
        .await
        .expect("aliases");
    aliases.sort();
    aliases
}

async fn count(client: &Client, sql: &str, id: &str) -> i64 {
    client.query_one(sql, &[&id]).await.expect("count").get(0)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn identify_and_alias_follow_the_typescript_identity_rules() {
    let database = TestDatabase::start("").await;
    let url = database.url();

    let client = connect_ready(&url).await;
    seed(&client).await;
    drop(client);

    let now = ts("2026-11-30T12:00:00.500Z");
    let request_time = now.timestamp_millis().to_string();
    let router = fr_api::router_with_state(AppState::with_clock(&url, now));
    let bearer = Some("Bearer test_identify_key");
    let secret = Some("Bearer sk_identify_secret");
    let client = connect_ready(&url).await;

    // 1. Unknown key: the exact 401 body, before the id is read, with the request time header.
    let (status, headers, body) = post(
        &router,
        "/v1/subscribers/identify",
        Some("Bearer unknown_key"),
        Some(r#"{"app_user_id":"a","new_app_user_id":"b"}"#),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body, json!({ "code": 7225, "message": "Invalid API Key." }));
    assert_eq!(
        headers
            .get("x-revenuecat-request-time")
            .expect("x-revenuecat-request-time")
            .to_str()
            .unwrap(),
        request_time
    );

    // 2. Body validation: both ids go through userId(), with the exact 400 body.
    for body_text in [
        r#"{"app_user_id":"a"}"#,
        r#"{"new_app_user_id":"b"}"#,
        r#"{"app_user_id":"","new_app_user_id":"b"}"#,
        r#"{"app_user_id":"a","new_app_user_id":""}"#,
        &format!(
            r#"{{"app_user_id":"a","new_app_user_id":"{}"}}"#,
            "x".repeat(101)
        ),
        "not json",
    ] {
        let (status, headers, body) =
            post(&router, "/v1/subscribers/identify", bearer, Some(body_text)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body_text}: {body}");
        assert_eq!(body, invalid_app_user_id(), "{body_text}");
        assert_eq!(
            headers
                .get("x-revenuecat-request-time")
                .expect("x-revenuecat-request-time")
                .to_str()
                .unwrap(),
            request_time,
            "{body_text}"
        );
    }

    // A JSON null body is a TypeError in the TypeScript handler: the generic 500, never a 4xx.
    let (status, _, body) = post(&router, "/v1/subscribers/identify", bearer, Some("null")).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(
        body,
        json!({ "code": 7110, "message": "Internal server error." })
    );

    // 3. Anonymous login with a new id: 201, the anonymous customer survives, its purchase comes
    //    along, and the body carries the customer's old last_seen (touch happens after).
    let (status, headers, body) = post(
        &router,
        "/v1/subscribers/identify",
        secret,
        Some(&json!({ "app_user_id": ANON, "new_app_user_id": "fresh_user" }).to_string()),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(
        headers
            .get("x-revenuecat-request-time")
            .expect("x-revenuecat-request-time")
            .to_str()
            .unwrap(),
        request_time
    );
    let subscriber = &body["subscriber"];
    assert_eq!(subscriber["original_app_user_id"], json!(ANON));
    assert_eq!(subscriber["first_seen"], json!("2026-01-01T10:00:00Z"));
    assert_eq!(subscriber["last_seen"], json!("2026-01-02T10:00:00Z"));
    assert_eq!(
        subscriber["subscriptions"]["pro_monthly"]["store"],
        json!("test_store")
    );
    assert_eq!(
        subscriber["entitlements"]["pro"]["product_identifier"],
        json!("pro_monthly")
    );
    // identify never includes attributes, even with a secret key.
    assert!(subscriber.get("subscriber_attributes").is_none());
    assert_eq!(
        aliases(&client, "cus_anon").await,
        vec![ANON.to_owned(), "fresh_user".to_owned()]
    );
    let last_seen: DateTime<Utc> = client
        .query_one(
            "select last_seen from customers where id = $1",
            &[&"cus_anon"],
        )
        .await
        .expect("row")
        .get(0);
    assert_eq!(last_seen, now, "touch advanced last_seen");
    assert_eq!(
        count(
            &client,
            "select count(*) from customers where original_app_user_id = $1",
            "fresh_user"
        )
        .await,
        0,
        "no extra customer was created"
    );

    // 4. Logging into an existing named customer: 200 and a full merge of the anonymous customer.
    let (status, _, body) = post(
        &router,
        "/v1/subscribers/identify",
        bearer,
        Some(&json!({ "app_user_id": ANON2, "new_app_user_id": "existing_user" }).to_string()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["subscriber"]["original_app_user_id"],
        json!("existing_user")
    );
    assert_eq!(
        aliases(&client, "cus_existing").await,
        vec![ANON2.to_owned(), "existing_user".to_owned()]
    );
    assert_eq!(
        count(
            &client,
            "select count(*) from customers where id = $1",
            "cus_anon2"
        )
        .await,
        0,
        "the merged customer is deleted"
    );
    let moved_sub: String = client
        .query_one(
            "select customer_id from subscriptions where id = $1",
            &[&"sub_anon2"],
        )
        .await
        .expect("subscription row")
        .get(0);
    assert_eq!(moved_sub, "cus_existing");
    // Each merge table names its customer column; check every fixture moved.
    for (sql, id) in [
        (
            "select count(*) from transactions where id = $1 and customer_id = $2",
            "txn_anon2",
        ),
        (
            "select count(*) from events where id = $1 and customer_id = $2",
            "evt_anon2",
        ),
        (
            "select count(*) from sdk_events where id = $1 and customer_id = $2",
            "sdk_evt_anon2",
        ),
        (
            "select count(*) from support_tickets where id = $1 and customer_id = $2",
            "tkt_anon2",
        ),
    ] {
        let moved: i64 = client
            .query_one(sql, &[&id, &"cus_existing"])
            .await
            .expect("moved row")
            .get(0);
        assert_eq!(moved, 1, "{id} moved");
    }

    // Attributes: missing ones are copied, the surviving customer's value wins.
    let attributes: Vec<(String, Option<String>)> = client
        .query(
            "select key, value from customer_attributes where customer_id = $1 order by key",
            &[&"cus_existing"],
        )
        .await
        .expect("attributes")
        .iter()
        .map(|row| (row.get("key"), row.get("value")))
        .collect();
    assert_eq!(
        attributes,
        vec![
            ("$email".to_owned(), Some("anon2@example.com".to_owned())),
            ("team".to_owned(), Some("existing".to_owned())),
        ]
    );

    // Currency: 100 (surviving) + 105 (anonymous) - the duplicated 100 grant = 105, once.
    let balance: i32 = client
        .query_one(
            "select balance from virtual_currency_balances where customer_id = $1 and code = $2",
            &[&"cus_existing", &"GLD"],
        )
        .await
        .expect("balance")
        .get(0);
    assert_eq!(balance, 105);
    assert_eq!(
        count(
            &client,
            "select count(*) from virtual_currency_balances where customer_id = $1",
            "cus_anon2"
        )
        .await,
        0
    );
    let ledger: Vec<(String, i32)> = client
        .query(
            "select id, amount from virtual_currency_transactions where customer_id = $1 order by id",
            &[&"cus_existing"],
        )
        .await
        .expect("ledger")
        .iter()
        .map(|row| (row.get("id"), row.get("amount")))
        .collect();
    assert_eq!(
        ledger,
        vec![
            ("vct_anon2_new".to_owned(), 5),
            ("vct_existing".to_owned(), 100),
        ],
        "the duplicate grant row is deleted, not moved"
    );
    assert_eq!(
        count(
            &client,
            "select count(*) from customer_activity where customer_id = $1",
            "cus_existing"
        )
        .await,
        // The merged customer keeps the source's day (`2026-07-01`) and the identify request's own
        // `touch` records `2026-11-30`, exactly like the TypeScript's `touch` + `mergeCustomers`.
        2,
        "the activity day moved and the request's own day was recorded"
    );

    // 5. Android alias: 200 {}, the alias is added and last_seen is not touched.
    let (status, headers, body) = post(
        &router,
        &format!(
            "/v1/subscribers/{}/alias",
            ANON3.replace('$', "%24").replace(':', "%3A")
        ),
        bearer,
        Some(r#"{"new_app_user_id":"recovered_user"}"#),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, json!({}));
    assert_eq!(
        headers
            .get("x-revenuecat-request-time")
            .expect("x-revenuecat-request-time")
            .to_str()
            .unwrap(),
        request_time
    );
    assert_eq!(
        aliases(&client, "cus_anon3").await,
        vec![ANON3.to_owned(), "recovered_user".to_owned()]
    );
    let anon3_last_seen: DateTime<Utc> = client
        .query_one(
            "select last_seen from customers where id = $1",
            &[&"cus_anon3"],
        )
        .await
        .expect("row")
        .get(0);
    assert_eq!(
        anon3_last_seen,
        ts("2026-01-06T10:00:00Z"),
        "alias does not touch the customer"
    );

    // 6. A non-anonymous old id neither aliases nor merges: the new id becomes a fresh customer.
    let (status, _, body) = post(
        &router,
        "/v1/subscribers/identify",
        bearer,
        Some(r#"{"app_user_id":"existing_user","new_app_user_id":"other_user"}"#),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(
        body["subscriber"]["original_app_user_id"],
        json!("other_user")
    );
    assert_eq!(
        aliases(&client, "cus_existing").await,
        vec![ANON2.to_owned(), "existing_user".to_owned()],
        "existing_user gained no alias"
    );
    assert_eq!(
        count(
            &client,
            "select count(*) from customers where original_app_user_id = $1",
            "other_user"
        )
        .await,
        1
    );

    // 7. Alias validation and auth, in the TypeScript order (body id first, then the path id).
    let (status, _, body) = post(
        &router,
        &format!("/v1/subscribers/{ANON3}/alias"),
        bearer,
        Some(r#"{}"#),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body, invalid_app_user_id());
    let (status, _, body) = post(
        &router,
        &format!("/v1/subscribers/{ANON3}/alias"),
        Some("Bearer unknown_key"),
        Some(r#"{"new_app_user_id":"x"}"#),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body, json!({ "code": 7225, "message": "Invalid API Key." }));

    // 8. The path id is decoded twice (Hono then userId), like the subscriber route.
    let (status, _, body) = post(
        &router,
        "/v1/subscribers/alias%2520user/alias",
        bearer,
        Some(r#"{"new_app_user_id":"double_decoded"}"#),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, json!({}));
    assert_eq!(
        count(
            &client,
            "select count(*) from customers where original_app_user_id = $1",
            "double_decoded"
        )
        .await,
        1,
        "the second decode made `alias user`, a new non-anonymous id, so a fresh customer was created"
    );

    // 9. An old id that has a named alias is not "only anonymous": it is not merged into the target.
    let (status, _, _) = post(
        &router,
        "/v1/subscribers/identify",
        bearer,
        Some(&json!({ "app_user_id": ANON3, "new_app_user_id": "fresh_user" }).to_string()),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "fresh_user already exists (anonymous customer), so 200"
    );
    assert_eq!(
        aliases(&client, "cus_anon3").await,
        vec![ANON3.to_owned(), "recovered_user".to_owned()],
        "the anonymous customer with a named alias was not merged away"
    );
    assert_eq!(
        count(
            &client,
            "select count(*) from customers where id = $1",
            "cus_anon3"
        )
        .await,
        1
    );
}
