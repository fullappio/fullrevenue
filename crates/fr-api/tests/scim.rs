#![recursion_limit = "512"]

//! SCIM 2.0 against a real database: tokens, discovery, Users and Groups CRUD, filters, pagination,
//! ETags, PATCH exactly as Okta and Microsoft Entra ID send it, role mappings and deprovisioning.
//!
//! Ported from `ee/test/scim.test.ts` and `ee/test/scim-filter.test.ts` and driven through the axum
//! router (`tower::ServiceExt::oneshot`) on a migrated, seeded throwaway SQLite database — see
//! [`ee_common`]. Every document is asserted whole where the TypeScript asserts it whole.
//!
//! Fixed clock: `2026-09-01T12:00:00Z`.

mod ee_common;

use std::sync::Arc;

use http::{Method, StatusCode};

use serde_json::{Value, json};

use fr_db::Executor;

use ee_common::{
    FakeTransport, PUBLIC_URL, app, call, database, get, now, raw_call, scim_error,
    scim_with_headers, state, state_at,
};

const SEED: &str = include_str!("sqlite/ee_scim_seed.sql");
const ORG: &str = "org_scim_acme";
/// The audit rows in insertion order. The TypeScript's Postgres query orders by the heap position
/// (`ctid`); SQLite's implicit `rowid` is the same thing.
const AUDIT_ACTIONS_SQL: &str =
    "select action from ee_org_audit_logs where org_id = $1 order by rowid";
/// Every `data` document as one text, to prove no audit row leaked a token. `string_agg` has no
/// SQLite equivalent under that name; `group_concat` is the same aggregate.
const AUDIT_DATA_SQL: &str =
    "select group_concat(data, ' ') from ee_org_audit_logs where org_id = $1";
const BASE: &str = "https://dash.example.com/scim/v2";
const USER: &str = "urn:ietf:params:scim:schemas:core:2.0:User";
const GROUP: &str = "urn:ietf:params:scim:schemas:core:2.0:Group";
const ENT: &str = "urn:ietf:params:scim:schemas:extension:enterprise:2.0:User";
const PATCH: &str = "urn:ietf:params:scim:api:messages:2.0:PatchOp";
const OWNER: &str = "fr_session=sess_scim_owner";
const ALICE: &str = "fr_session=sess_scim_alice";
const OTHER_OWNER: &str = "fr_session=sess_scim_other";

async fn new_token(router: &axum::Router, cookie: &str) -> (String, String) {
    new_token_for(router, cookie, ORG).await
}

async fn new_token_for(router: &axum::Router, cookie: &str, org_id: &str) -> (String, String) {
    let (status, body, _) = call(
        router,
        Method::POST,
        &format!("/v2/organizations/{org_id}/scim/tokens"),
        &[("cookie", cookie)],
        Some(&json!({ "name": "Okta" })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    (
        body["token"].as_str().expect("token").to_owned(),
        body["id"].as_str().expect("id").to_owned(),
    )
}

async fn scim(
    router: &axum::Router,
    token: &str,
    method: Method,
    path: &str,
    body: Option<&Value>,
) -> (StatusCode, Value, http::HeaderMap) {
    let path = format!("{BASE}{path}");
    scim_with_headers(router, token, method, &path, &[], body).await
}

async fn create_user(router: &axum::Router, token: &str, user_name: &str) -> Value {
    let (status, body, _) = scim(
        router,
        token,
        Method::POST,
        "/Users",
        Some(&json!({
            "schemas": [USER],
            "userName": user_name,
            "name": { "givenName": user_name.split('@').next().unwrap_or(user_name), "familyName": "Test" },
            "emails": [{ "value": user_name, "type": "work", "primary": true }],
            "active": true,
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{user_name}: {body}");
    body
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn tokens_are_shown_once_hashed_and_revoked() {
    let (_database, url) = database(SEED).await;
    let router = app(state(&url, Arc::new(FakeTransport::new())));
    let (token, token_id) = new_token(&router, OWNER).await;

    // `rdscim_` and 64 lower-case hex characters; only the hash is stored.
    let rest = token.strip_prefix("rdscim_").expect("prefix");
    assert_eq!(rest.len(), 64);
    assert!(
        rest.bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    );

    let client = fr_db::connect(&url).await.expect("connection");
    let row = client
        .query_one(
            "select token_hash, prefix from ee_scim_tokens where id = $1",
            &[&token_id],
        )
        .await
        .expect("token row");
    let hash: String = row.get("token_hash");
    assert!(!hash.contains(rest));
    assert_eq!(&hash, &fr_db::models::sha256_hex(&token));
    assert_eq!(row.get::<_, String>("prefix"), token[..13].to_owned());

    // The list never returns the token, and the create answer carried the SCIM base URL.
    let (status, list) = get(
        &router,
        &format!("/v2/organizations/{ORG}/scim/tokens"),
        Some(OWNER),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(list["items"].as_array().expect("items").len(), 1);
    assert!(!list.to_string().contains(&token));
    assert_eq!(list["items"][0]["object"], "scim_token");
    assert_eq!(list["items"][0]["id"], token_id);
    assert_eq!(list["items"][0]["name"], "Okta");
    assert_eq!(list["items"][0]["revoked_at"], Value::Null);
    let (_, created, _) = call(
        &router,
        Method::POST,
        &format!("/v2/organizations/{ORG}/scim/tokens"),
        &[("cookie", OWNER)],
        Some(&json!({ "name": "Entra" })),
    )
    .await;
    assert_eq!(created["base_url"], json!(format!("{PUBLIC_URL}/scim/v2")));

    // A live token works; after revocation it answers 401 with the SCIM error body.
    let (status, _, _) = scim(&router, &token, Method::GET, "/Users", None).await;
    assert_eq!(status, StatusCode::OK);
    let (status, revoked, _) = call(
        &router,
        Method::DELETE,
        &format!("/v2/organizations/{ORG}/scim/tokens/{token_id}"),
        &[("cookie", OWNER)],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(revoked["revoked_at"], now().timestamp_millis());
    let (status, body, headers) = scim(&router, &token, Method::GET, "/Users", None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(
        body,
        scim_error(401, "This SCIM token is not valid or was revoked.", None)
    );
    assert!(
        headers["www-authenticate"]
            .to_str()
            .unwrap_or_default()
            .contains("Bearer")
    );

    let actions: Vec<String> = client
        .query(AUDIT_ACTIONS_SQL, &[&ORG])
        .await
        .expect("audit")
        .iter()
        .map(|row| row.get("action"))
        .collect();
    assert!(actions.contains(&"scim_token_created".to_owned()));
    assert!(actions.contains(&"scim_token_revoked".to_owned()));
    let audit: Option<String> = client
        .query_one(AUDIT_DATA_SQL, &[&ORG])
        .await
        .expect("audit text")
        .get(0);
    assert!(!audit.unwrap_or_default().contains(&token));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn discovery_and_authentication_match_the_typescript() {
    let (_database, url) = database(SEED).await;
    let router = app(state(&url, Arc::new(FakeTransport::new())));
    let (token, _) = new_token(&router, OWNER).await;

    let (status, spc, headers) =
        scim(&router, &token, Method::GET, "/ServiceProviderConfig", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers["content-type"], "application/scim+json");
    assert_eq!(spc["patch"], json!({ "supported": true }));
    assert_eq!(spc["bulk"]["supported"], false);
    assert_eq!(
        spc["filter"],
        json!({ "supported": true, "maxResults": 200 })
    );
    assert_eq!(spc["changePassword"]["supported"], false);
    assert_eq!(spc["sort"]["supported"], false);
    assert_eq!(spc["etag"], json!({ "supported": true }));
    assert_eq!(spc["authenticationSchemes"][0]["type"], "oauthbearertoken");

    let (_, types, _) = scim(&router, &token, Method::GET, "/ResourceTypes", None).await;
    let ids: Vec<&str> = types["Resources"]
        .as_array()
        .expect("resources")
        .iter()
        .filter_map(|resource| resource["id"].as_str())
        .collect();
    assert_eq!(ids, ["User", "Group"]);
    let (_, user_type, _) = scim(&router, &token, Method::GET, "/ResourceTypes/User", None).await;
    assert_eq!(user_type["endpoint"], "/Users");
    assert_eq!(user_type["schema"], USER);
    assert_eq!(
        user_type["schemaExtensions"],
        json!([{ "schema": ENT, "required": false }])
    );

    let (_, schemas, _) = scim(&router, &token, Method::GET, "/Schemas", None).await;
    assert_eq!(schemas["totalResults"], 3);
    let (status, user_schema, _) = scim(
        &router,
        &token,
        Method::GET,
        &format!("/Schemas/{USER}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let attributes = user_schema["attributes"].as_array().expect("attributes");
    let user_name = attributes
        .iter()
        .find(|attribute| attribute["name"] == "userName")
        .expect("userName");
    assert_eq!(user_name["required"], true);
    assert_eq!(user_name["uniqueness"], "server");
    assert_eq!(user_name["caseExact"], false);
    let (status, _, _) = scim(
        &router,
        &token,
        Method::GET,
        &format!("/Schemas/{ENT}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, body, _) = scim(&router, &token, Method::GET, "/Schemas/urn:nope", None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body, scim_error(404, "Schema not found.", None));
    let (status, body, _) = scim(&router, &token, Method::GET, "/Bulk", None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(
        body,
        scim_error(
            404,
            "This SCIM endpoint does not exist. Bulk and /Me are not supported.",
            None
        )
    );

    // Missing, malformed and unknown tokens are refused with 401 and `WWW-Authenticate`.
    for header in [
        None,
        Some("nope"),
        Some("rdscim_0000000000000000000000000000000000000000000000000000000000000000"),
    ] {
        let mut headers: Vec<(&str, &str)> = Vec::new();
        if let Some(header) = header {
            let authorization = format!("Bearer {header}");
            headers.push(("authorization", Box::leak(authorization.into_boxed_str())));
        }
        let (status, body, response_headers) = call(
            &router,
            Method::GET,
            &format!("{BASE}/Users"),
            &headers,
            None,
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert_eq!(
            body["schemas"],
            json!(["urn:ietf:params:scim:api:messages:2.0:Error"])
        );
        assert_eq!(body["status"], "401");
        assert!(
            response_headers["www-authenticate"]
                .to_str()
                .unwrap_or_default()
                .contains("Bearer")
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn another_organizations_token_never_sees_or_claims_an_account() {
    let (_database, url) = database(SEED).await;
    let router = app(state(&url, Arc::new(FakeTransport::new())));
    let (token, _) = new_token(&router, OWNER).await;
    let (status, alice, _) = scim(
        &router,
        &token,
        Method::POST,
        "/Users",
        Some(&json!({ "schemas": [USER], "userName": "alice2@acme.test" })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{alice}");

    let (other_token, _) = new_token_for(&router, OTHER_OWNER, "org_scim_other").await;
    let alice_id = alice["id"].as_str().expect("id");
    let (status, _, _) = scim(
        &router,
        &other_token,
        Method::GET,
        &format!("/Users/{alice_id}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (_, theirs, _) = scim(&router, &other_token, Method::GET, "/Users", None).await;
    assert_eq!(theirs["totalResults"], 0);
    let (status, _, _) = scim(
        &router,
        &other_token,
        Method::DELETE,
        &format!("/Users/{alice_id}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Their organization did not verify acme.test, so it cannot claim the account either.
    let (status, claim, _) = scim(
        &router,
        &other_token,
        Method::POST,
        "/Users",
        Some(&json!({ "schemas": [USER], "userName": "alice@acme.test" })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(claim["scimType"], "invalidValue");
    assert!(
        claim["detail"]
            .as_str()
            .unwrap_or_default()
            .contains("not on a domain this organization verified")
    );
    let (status, _, _) = scim(
        &router,
        &token,
        Method::GET,
        &format!("/Users/{alice_id}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn users_are_created_listed_filtered_and_paginated() {
    let (_database, url) = database(SEED).await;
    let router = app(state(&url, Arc::new(FakeTransport::new())));
    let (token, _) = new_token(&router, OWNER).await;
    let client = fr_db::connect(&url).await.expect("connection");

    // A full document: Location, ETag, meta, the extension and no password echo.
    let mut body = json!({
        "schemas": [USER, ENT],
        "userName": "Alice@Acme.test",
        "externalId": "00uA",
        "password": "Secret123!",
        "title": "Engineer",
        "name": { "givenName": "Alice", "familyName": "Liddell" },
        "displayName": "Alice Liddell",
        "emails": [{ "value": "alice.liddell@acme.test", "type": "work", "primary": true }],
    });
    body.as_object_mut()
        .expect("object")
        .insert(ENT.to_owned(), json!({ "department": "R&D" }));
    let (status, created, headers) =
        scim(&router, &token, Method::POST, "/Users", Some(&body)).await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    assert_eq!(headers["content-type"], "application/scim+json");
    let id = created["id"].as_str().expect("id").to_owned();
    assert_eq!(headers["location"], format!("{BASE}/Users/{id}"));
    assert_eq!(headers["etag"], "W/\"1\"");
    assert_eq!(created["schemas"], json!([USER, ENT]));
    assert_eq!(created["userName"], "Alice@Acme.test");
    assert_eq!(created["externalId"], "00uA");
    assert_eq!(created["active"], true);
    assert_eq!(created["title"], "Engineer");
    assert_eq!(created["displayName"], "Alice Liddell");
    assert_eq!(created[ENT], json!({ "department": "R&D" }));
    assert_eq!(created["meta"]["resourceType"], "User");
    assert_eq!(created["meta"]["location"], format!("{BASE}/Users/{id}"));
    assert_eq!(created["meta"]["version"], "W/\"1\"");
    assert!(
        created["meta"]["created"]
            .as_str()
            .unwrap_or_default()
            .starts_with("2026-09-01T12:00:00.000Z")
    );
    assert!(!created.to_string().contains("Secret123!"));

    let user = client
        .query_one(
            "select u.id, u.password_hash, u.name, m.source, m.active, m.role from users u \
             join ee_org_members m on m.user_id = u.id \
             where u.email = 'alice.liddell@acme.test' and m.org_id = $1",
            &[&ORG],
        )
        .await
        .expect("account and membership");
    assert_eq!(user.get::<_, Option<String>>("password_hash"), None);
    assert_eq!(
        user.get::<_, Option<String>>("name").as_deref(),
        Some("Alice Liddell")
    );
    assert_eq!(user.get::<_, String>("source"), "scim");
    assert!(user.get::<_, bool>("active"));
    assert_eq!(user.get::<_, String>("role"), "member");

    // GET, If-None-Match (304) and an unknown id (404).
    let (status, shown, _) =
        scim(&router, &token, Method::GET, &format!("/Users/{id}"), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(shown["userName"], "Alice@Acme.test");
    let (status, body, headers) = scim_with_headers(
        &router,
        &token,
        Method::GET,
        &format!("{BASE}/Users/{id}"),
        &[("if-none-match", "W/\"1\"")],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_MODIFIED);
    assert_eq!(body, Value::Null);
    assert_eq!(headers["etag"], "W/\"1\"");
    let (status, projected, _) = scim(
        &router,
        &token,
        Method::GET,
        &format!("/Users/{id}?attributes=userName,emails.value"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let mut keys: Vec<&str> = projected
        .as_object()
        .expect("object")
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    assert_eq!(keys, ["emails", "id", "schemas", "userName"]);
    assert_eq!(
        projected["emails"],
        json!([{ "value": "alice.liddell@acme.test" }])
    );
    let (status, body, _) = scim(&router, &token, Method::GET, "/Users/scu_nope", None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body, scim_error(404, "User not found.", None));

    // Duplicates (any case), a missing userName and an unverified domain.
    for (body, status, scim_type) in [
        (
            json!({ "schemas": [USER], "userName": "ALICE.LIDDELL@acme.TEST" }),
            StatusCode::CONFLICT,
            "uniqueness",
        ),
        (
            json!({ "schemas": [USER], "emails": [{ "value": "x@acme.test" }] }),
            StatusCode::BAD_REQUEST,
            "invalidValue",
        ),
        (
            json!({ "schemas": [USER], "userName": "eve", "emails": [{ "value": "eve@evil.test", "primary": true }] }),
            StatusCode::BAD_REQUEST,
            "invalidValue",
        ),
        (
            json!({ "schemas": [USER], "userName": "carol" }),
            StatusCode::BAD_REQUEST,
            "invalidValue",
        ),
    ] {
        let (actual, response, _) =
            scim(&router, &token, Method::POST, "/Users", Some(&body)).await;
        assert_eq!(actual, status, "{body}: {response}");
        assert_eq!(
            response["schemas"],
            json!(["urn:ietf:params:scim:api:messages:2.0:Error"])
        );
        assert_eq!(response["scimType"], scim_type);
    }
    let (_, foreign, _) = scim(
        &router,
        &token,
        Method::POST,
        "/Users",
        Some(&json!({ "schemas": [USER], "userName": "eve", "emails": [{ "value": "eve@evil.test", "primary": true }] })),
    )
    .await;
    assert!(
        foreign["detail"]
            .as_str()
            .unwrap_or_default()
            .contains("evil.test")
    );

    // A body that is not JSON is `invalidSyntax`; plain application/json is accepted.
    let authorization = format!("Bearer {token}");
    let (status, body, _) = raw_call(
        &router,
        Method::POST,
        &format!("{BASE}/Users"),
        &[("authorization", authorization.as_str())],
        Some(b"{not json".to_vec()),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["scimType"], "invalidSyntax");
    let (status, _, _) = scim(
        &router,
        &token,
        Method::POST,
        "/Users",
        Some(&json!({ "schemas": [USER], "userName": "dave@acme.test" })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);

    // More people, then filters, attributes and pagination.
    let (_, bob, _) = scim(
        &router,
        &token,
        Method::POST,
        "/Users",
        Some(&json!({
            "schemas": [USER],
            "userName": "bob@acme.test",
            "externalId": "ext-B",
            "title": "Sales",
            "emails": [
                { "value": "bob@acme.test", "type": "work" },
                { "value": "bobby@acme.test", "type": "home" },
            ],
        })),
    )
    .await;
    assert_eq!(bob["externalId"], "ext-B");
    for index in 0..4 {
        create_user(&router, &token, &format!("user{index}@acme.test")).await;
    }
    let (status, all, _) = scim(&router, &token, Method::GET, "/Users", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(all["totalResults"], 7);
    assert_eq!(all["startIndex"], 1);
    assert_eq!(all["itemsPerPage"], 7);

    let filter = |filter: &str| format!("/Users?filter={}", v2_encode(filter));
    let (_, names, _) = scim(
        &router,
        &token,
        Method::GET,
        &filter("userName eq \"ALICE@ACME.TEST\""),
        None,
    )
    .await;
    assert_eq!(names["totalResults"], 1);
    let (_, external, _) = scim(
        &router,
        &token,
        Method::GET,
        &filter("externalId eq \"ext-B\""),
        None,
    )
    .await;
    assert_eq!(external["Resources"][0]["userName"], "bob@acme.test");
    let (_, upper, _) = scim(
        &router,
        &token,
        Method::GET,
        &filter("externalId eq \"EXT-B\""),
        None,
    )
    .await;
    assert_eq!(upper["totalResults"], 0);
    let (_, path_filter, _) = scim(
        &router,
        &token,
        Method::GET,
        &filter("emails[type eq \"work\"].value eq \"bob@acme.test\""),
        None,
    )
    .await;
    assert_eq!(path_filter["Resources"][0]["userName"], "bob@acme.test");
    let (_, home, _) = scim(
        &router,
        &token,
        Method::GET,
        &filter("emails[type eq \"home\"].value eq \"bob@acme.test\""),
        None,
    )
    .await;
    assert_eq!(home["totalResults"], 0);
    let (_, or_filter, _) = scim(
        &router,
        &token,
        Method::GET,
        &filter("userName eq \"alice@acme.test\" or userName eq \"bob@acme.test\""),
        None,
    )
    .await;
    assert_eq!(or_filter["totalResults"], 2);
    let (_, not_filter, _) = scim(
        &router,
        &token,
        Method::GET,
        &filter("userName sw \"user\" and not (userName eq \"user0@acme.test\")"),
        None,
    )
    .await;
    assert_eq!(not_filter["totalResults"], 3);
    let (_, present, _) = scim(&router, &token, Method::GET, &filter("title pr"), None).await;
    assert_eq!(present["totalResults"], 2);
    let (status, bad, _) = scim(&router, &token, Method::GET, &filter("userName eq"), None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(bad["scimType"], "invalidFilter");
    let (_, regex, _) = scim(
        &router,
        &token,
        Method::GET,
        &filter("userName regex \"x\""),
        None,
    )
    .await;
    assert_eq!(regex["scimType"], "invalidFilter");

    let (_, page, _) = scim(
        &router,
        &token,
        Method::GET,
        "/Users?startIndex=1&count=3",
        None,
    )
    .await;
    assert_eq!(page["totalResults"], 7);
    assert_eq!(page["itemsPerPage"], 3);
    let (_, last, _) = scim(
        &router,
        &token,
        Method::GET,
        "/Users?startIndex=7&count=3",
        None,
    )
    .await;
    assert_eq!(last["itemsPerPage"], 1);
    let (_, zero, _) = scim(&router, &token, Method::GET, "/Users?count=0", None).await;
    assert_eq!(zero["totalResults"], 7);
    assert_eq!(zero["itemsPerPage"], 0);
    assert_eq!(zero["Resources"], json!([]));
    let (_, capped, _) = scim(&router, &token, Method::GET, "/Users?count=1000", None).await;
    assert_eq!(capped["itemsPerPage"], 7);
    let mut seen = std::collections::BTreeSet::new();
    for start in (1..=7).step_by(2) {
        let (_, chunk, _) = scim(
            &router,
            &token,
            Method::GET,
            &format!("/Users?startIndex={start}&count=2"),
            None,
        )
        .await;
        for resource in chunk["Resources"].as_array().expect("resources") {
            seen.insert(resource["id"].as_str().expect("id").to_owned());
        }
    }
    assert_eq!(seen.len(), 7);

    let (_, projected, _) = scim(
        &router,
        &token,
        Method::GET,
        &format!(
            "/Users?filter={}&attributes=userName,emails.value",
            v2_encode("userName eq \"bob@acme.test\"")
        ),
        None,
    )
    .await;
    let resource = &projected["Resources"][0];
    let mut keys: Vec<&str> = resource
        .as_object()
        .expect("object")
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    assert_eq!(keys, ["emails", "id", "schemas", "userName"]);
    assert_eq!(
        resource["emails"],
        json!([{ "value": "bob@acme.test" }, { "value": "bobby@acme.test" }])
    );
    let (_, excluded, _) = scim(
        &router,
        &token,
        Method::GET,
        &format!(
            "/Users?filter={}&excludedAttributes=emails,name",
            v2_encode("userName eq \"bob@acme.test\"")
        ),
        None,
    )
    .await;
    let resource = &excluded["Resources"][0];
    assert!(resource.get("emails").is_none());
    assert!(resource.get("name").is_none());
    assert_eq!(resource["userName"], "bob@acme.test");
}

fn v2_encode(value: &str) -> String {
    let mut out = String::new();
    for byte in value.as_bytes() {
        match byte {
            b'A'..=b'Z'
            | b'a'..=b'z'
            | b'0'..=b'9'
            | b'-'
            | b'_'
            | b'.'
            | b'!'
            | b'~'
            | b'*'
            | b'\''
            | b'('
            | b')' => out.push(*byte as char),
            b' ' => out.push_str("%20"),
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn put_patch_and_etags_follow_rfc_7644() {
    let (_database, url) = database(SEED).await;
    let router = app(state(&url, Arc::new(FakeTransport::new())));
    let (token, _) = new_token(&router, OWNER).await;
    let client = fr_db::connect(&url).await.expect("connection");
    let alice = create_user(&router, &token, "alice@acme.test").await;
    let id = alice["id"].as_str().expect("id").to_owned();

    // PUT replaces every non-core attribute and bumps the version.
    let (status, put, _) = scim_with_headers(
        &router,
        &token,
        Method::PUT,
        &format!("{BASE}/Users/{id}"),
        &[("if-match", "W/\"1\"")],
        Some(&json!({
            "schemas": [USER],
            "userName": "alice@acme.test",
            "displayName": "Alice L",
            "emails": [{ "value": "alice@acme.test", "primary": true }],
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{put}");
    assert_eq!(put["displayName"], "Alice L");
    assert_eq!(put["active"], true);
    assert_eq!(put["meta"]["version"], "W/\"2\"");
    assert!(put.get("title").is_none());

    // A stale If-Match is a 412 on PUT, PATCH and DELETE; `*` always matches.
    for method in [Method::PUT, Method::PATCH, Method::DELETE] {
        let body = match method {
            Method::PUT => Some(json!({ "schemas": [USER], "userName": "alice@acme.test" })),
            Method::PATCH => Some(
                json!({ "schemas": [PATCH], "Operations": [{ "op": "replace", "path": "title", "value": "x" }] }),
            ),
            _ => None,
        };
        let (status, body, _) = scim_with_headers(
            &router,
            &token,
            method.clone(),
            &format!("{BASE}/Users/{id}"),
            &[("if-match", "W/\"9\"")],
            body.as_ref(),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::PRECONDITION_FAILED,
            "{method:?}: {body}"
        );
        assert_eq!(
            body["schemas"],
            json!(["urn:ietf:params:scim:api:messages:2.0:Error"])
        );
    }
    let (status, _, _) = scim_with_headers(
        &router,
        &token,
        Method::PUT,
        &format!("{BASE}/Users/{id}"),
        &[("if-match", "*")],
        Some(&json!({ "schemas": [USER], "userName": "alice@acme.test" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // A new userName and address on a verified domain move the account's email too.
    let (status, moved, _) = scim(
        &router,
        &token,
        Method::PUT,
        &format!("/Users/{id}"),
        Some(&json!({ "schemas": [USER], "userName": "alice.l@acme.test" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{moved}");
    let emails: Vec<String> = client
        .query(
            "select email from users where id = (select user_id from ee_scim_users where id = $1)",
            &[&id],
        )
        .await
        .expect("account")
        .iter()
        .map(|row| row.get("email"))
        .collect();
    assert_eq!(emails, ["alice.l@acme.test"]);

    create_user(&router, &token, "bob@acme.test").await;
    let (status, clash, _) = scim(
        &router,
        &token,
        Method::PUT,
        &format!("/Users/{id}"),
        Some(&json!({ "schemas": [USER], "userName": "BOB@acme.test" })),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(clash["scimType"], "uniqueness");
    let (status, _, _) = scim(
        &router,
        &token,
        Method::PUT,
        &format!("/Users/{id}"),
        Some(&json!({ "schemas": [USER], "userName": "alice@evil.test" })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // PATCH as Okta sends it: no path, an object value.
    let patch = |ops: Value| {
        let router = router.clone();
        let token = token.clone();
        let path = format!("{BASE}/Users/{id}");
        async move {
            scim_with_headers(
                &router,
                &token,
                Method::PATCH,
                &path,
                &[],
                Some(&json!({ "schemas": [PATCH], "Operations": ops })),
            )
            .await
        }
    };
    let (status, off, _) = patch(json!([{ "op": "replace", "value": { "active": false } }])).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(off["active"], false);
    let member_active: bool = client
        .query_one(
            "select active from ee_org_members where org_id = $1 \
             and user_id = (select user_id from ee_scim_users where id = $2)",
            &[&ORG, &id],
        )
        .await
        .expect("membership")
        .get(0);
    assert!(!member_active);
    let (_, back, _) = patch(json!([{ "op": "replace", "value": { "active": true } }])).await;
    assert_eq!(back["active"], true);

    // Entra: capitalised op, a path, and a string boolean.
    let (_, off, _) = patch(json!([{ "op": "Replace", "path": "active", "value": "False" }])).await;
    assert_eq!(off["active"], false);
    let (_, on, _) = patch(json!([{ "op": "Replace", "path": "active", "value": "True" }])).await;
    assert_eq!(on["active"], true);

    // Dotted and schema-qualified keys without a path.
    let (status, dotted, _) = patch(json!([{
        "op": "replace",
        "value": { "name.givenName": "Alicia", "urn:ietf:params:scim:schemas:extension:enterprise:2.0:User:department": "Sales", "title": "Lead" },
    }]))
    .await;
    assert_eq!(status, StatusCode::OK, "{dotted}");
    assert_eq!(dotted["name"]["givenName"], "Alicia");
    assert_eq!(dotted[ENT]["department"], "Sales");
    assert_eq!(dotted["title"], "Lead");
    assert_eq!(dotted["schemas"], json!([USER, ENT]));

    // Paths, add/remove and the rename of the account's address.
    let (status, paths, _) = patch(json!([
        { "op": "Add", "path": "name.familyName", "value": "Liddell" },
        { "op": "Replace", "path": "displayName", "value": "Alicia Liddell" },
        { "op": "Replace", "path": "externalId", "value": "aad-1" },
        { "op": "Add", "path": "emails[type eq \"home\"].value", "value": "home@acme.test" },
        { "op": "Remove", "path": "title" },
    ]))
    .await;
    assert_eq!(status, StatusCode::OK, "{paths}");
    assert_eq!(paths["displayName"], "Alicia Liddell");
    assert_eq!(paths["externalId"], "aad-1");
    assert!(paths.get("title").is_none());
    // This user's earlier PUTs cleared `emails`, so the filtered add seeds one `home` element
    // (the TypeScript does the same: `seedOf` builds `{ type: "home" }`, then sets `value`).
    assert_eq!(
        paths["emails"],
        json!([{ "type": "home", "value": "home@acme.test" }])
    );
    let (_, renamed, _) = patch(json!([
        { "op": "replace", "path": "emails[type eq \"work\"].value", "value": "alicia@acme.test" },
        { "op": "replace", "path": "userName", "value": "alicia@acme.test" },
    ]))
    .await;
    assert_eq!(renamed["userName"], "alicia@acme.test");
    let email: String = client
        .query_one(
            "select email from users where id = (select user_id from ee_scim_users where id = $1)",
            &[&id],
        )
        .await
        .expect("account")
        .get(0);
    assert_eq!(email, "alicia@acme.test");

    // The SCIM error types the PATCH parser reports.
    for (ops, scim_type) in [
        (
            json!([{ "op": "replace", "path": "id", "value": "x" }]),
            "mutability",
        ),
        (
            json!([{ "op": "replace", "path": "active", "value": "maybe" }]),
            "invalidValue",
        ),
        (json!([{ "op": "remove" }]), "noTarget"),
        (
            json!([{ "op": "replace", "path": "emails[type", "value": "x" }]),
            "invalidPath",
        ),
    ] {
        let (status, body, _) = patch(ops.clone()).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{ops}");
        assert_eq!(body["scimType"], scim_type, "{ops}: {body}");
    }
    let (_, syntax, _) = scim_with_headers(
        &router,
        &token,
        Method::PATCH,
        &format!("{BASE}/Users/{id}"),
        &[],
        Some(&json!({ "Operations": "nope" })),
    )
    .await;
    assert_eq!(syntax["scimType"], "invalidSyntax");

    let actions: Vec<String> = client
        .query(AUDIT_ACTIONS_SQL, &[&ORG])
        .await
        .expect("audit")
        .iter()
        .map(|row| row.get("action"))
        .collect();
    for action in [
        "scim_user_created",
        "scim_user_deactivated",
        "scim_user_reactivated",
        "scim_user_updated",
    ] {
        assert!(
            actions.contains(&action.to_owned()),
            "{action}: {actions:?}"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn groups_match_role_mappings_and_reconcile_memberships() {
    let (_database, url) = database(SEED).await;
    let router = app(state(&url, Arc::new(FakeTransport::new())));
    let (token, _) = new_token(&router, OWNER).await;
    let client = fr_db::connect(&url).await.expect("connection");
    let alice = create_user(&router, &token, "alice@acme.test").await;
    let bob = create_user(&router, &token, "bob@acme.test").await;
    let carol = create_user(&router, &token, "carol@acme.test").await;
    let alice_id = alice["id"].as_str().expect("id").to_owned();
    let bob_id = bob["id"].as_str().expect("id").to_owned();
    let carol_id = carol["id"].as_str().expect("id").to_owned();

    // Creating the group with members gives them the mapped role at once.
    let (status, group, headers) = scim(
        &router,
        &token,
        Method::POST,
        "/Groups",
        Some(&json!({
            "schemas": [GROUP],
            "displayName": "Engineering",
            "externalId": "grp-1",
            "members": [{ "value": alice_id }, { "value": bob_id }],
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{group}");
    let group_id = group["id"].as_str().expect("id").to_owned();
    assert_eq!(headers["location"], format!("{BASE}/Groups/{group_id}"));
    assert_eq!(group["schemas"], json!([GROUP]));
    assert_eq!(group["displayName"], "Engineering");
    assert_eq!(group["meta"]["resourceType"], "Group");
    assert_eq!(group["meta"]["version"], "W/\"1\"");
    let members: Vec<&str> = group["members"]
        .as_array()
        .expect("members")
        .iter()
        .filter_map(|member| member["value"].as_str())
        .collect();
    assert_eq!(members, [alice_id.as_str(), bob_id.as_str()]);
    let role: String = client
        .query_one(
            "select role from memberships where project_id = 'proj_scim_acme' \
             and user_id = (select user_id from ee_scim_users where id = $1)",
            &[&alice_id],
        )
        .await
        .expect("membership")
        .get(0);
    assert_eq!(role, "viewer");

    // Duplicates (any case) and unknown members.
    let (status, duplicate, _) = scim(
        &router,
        &token,
        Method::POST,
        "/Groups",
        Some(&json!({ "schemas": [GROUP], "displayName": "engineering" })),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(duplicate["scimType"], "uniqueness");
    let (status, unknown, _) = scim(
        &router,
        &token,
        Method::POST,
        "/Groups",
        Some(&json!({ "schemas": [GROUP], "displayName": "Bad", "members": [{ "value": "scu_nope" }] })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(unknown["scimType"], "invalidValue");
    scim(
        &router,
        &token,
        Method::POST,
        "/Groups",
        Some(&json!({ "schemas": [GROUP], "displayName": "Sales" })),
    )
    .await;

    // Filters, member loading and the `groups` attribute of a User.
    let (_, by_name, _) = scim(
        &router,
        &token,
        Method::GET,
        &format!(
            "/Groups?filter={}&excludedAttributes=members",
            v2_encode("displayName eq \"ENGINEERING\"")
        ),
        None,
    )
    .await;
    assert_eq!(by_name["totalResults"], 1);
    assert!(by_name["Resources"][0].get("members").is_none());
    let (_, by_member, _) = scim(
        &router,
        &token,
        Method::GET,
        &format!(
            "/Groups?filter={}",
            v2_encode(&format!("members[value eq \"{alice_id}\"]"))
        ),
        None,
    )
    .await;
    assert_eq!(by_member["Resources"][0]["displayName"], "Engineering");
    let (_, all, _) = scim(&router, &token, Method::GET, "/Groups", None).await;
    assert_eq!(all["totalResults"], 2);
    let (_, user, _) = scim(
        &router,
        &token,
        Method::GET,
        &format!("/Users/{alice_id}"),
        None,
    )
    .await;
    assert_eq!(
        user["groups"],
        json!([{ "value": group_id, "display": "Engineering", "$ref": format!("{BASE}/Groups/{group_id}") }])
    );

    // PATCH as Okta (a value path) and Entra (a value array) send it.
    let patch_group = |ops: Value| {
        let router = router.clone();
        let token = token.clone();
        let path = format!("{BASE}/Groups/{group_id}");
        async move {
            scim_with_headers(
                &router,
                &token,
                Method::PATCH,
                &path,
                &[],
                Some(&json!({ "schemas": [PATCH], "Operations": ops })),
            )
            .await
        }
    };
    let (status, added, _) =
        patch_group(json!([{ "op": "add", "path": "members", "value": [{ "value": carol_id }] }]))
            .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(added["members"].as_array().expect("members").len(), 3);
    let (_, removed, _) = patch_group(
        json!([{ "op": "remove", "path": format!("members[value eq \"{alice_id}\"]") }]),
    )
    .await;
    let names: Vec<&str> = removed["members"]
        .as_array()
        .expect("members")
        .iter()
        .filter_map(|m| m["value"].as_str())
        .collect();
    assert_eq!(names.len(), 2);
    let (_, emptied, _) = patch_group(json!([{ "op": "Remove", "path": "members", "value": [{ "value": bob_id }, { "value": carol_id }] }])).await;
    assert_eq!(
        emptied.get("members").cloned().unwrap_or(json!([])),
        json!([])
    );
    let (_, replaced, _) = patch_group(json!([
        { "op": "replace", "path": "members", "value": [{ "value": alice_id }] },
        { "op": "replace", "value": { "id": group_id, "displayName": "Eng" } },
    ]))
    .await;
    assert_eq!(replaced["displayName"], "Eng");
    assert_eq!(
        replaced["members"],
        json!([{ "value": alice_id, "display": "alice@acme.test", "type": "User", "$ref": format!("{BASE}/Users/{alice_id}") }])
    );
    let (status, bad_member, _) = patch_group(
        json!([{ "op": "add", "path": "members", "value": [{ "value": "scu_nope" }] }]),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(bad_member["scimType"], "invalidValue");

    // PUT replaces the members; the dashboard list counts them.
    let (_, put, _) = scim(
        &router,
        &token,
        Method::PUT,
        &format!("/Groups/{group_id}"),
        Some(
            &json!({ "schemas": [GROUP], "displayName": "Eng", "members": [{ "value": bob_id }] }),
        ),
    )
    .await;
    assert_eq!(
        put["members"],
        json!([{ "value": bob_id, "display": "bob@acme.test", "type": "User", "$ref": format!("{BASE}/Users/{bob_id}") }])
    );
    let (status, list) = get(
        &router,
        &format!("/v2/organizations/{ORG}/scim/groups"),
        Some(OWNER),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let pairs: Vec<(String, i64)> = list["items"]
        .as_array()
        .expect("items")
        .iter()
        .map(|item| {
            (
                item["display_name"].as_str().expect("name").to_owned(),
                item["member_count"].as_i64().expect("count"),
            )
        })
        .collect();
    assert_eq!(pairs, [("Eng".to_owned(), 1), ("Sales".to_owned(), 0)]);

    // Deleting the group removes the mapped membership.
    let (status, body, _) = scim(
        &router,
        &token,
        Method::DELETE,
        &format!("/Groups/{group_id}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(body, Value::Null);
    let (status, _, _) = scim(
        &router,
        &token,
        Method::GET,
        &format!("/Groups/{group_id}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(
        client
            .query(
                "select 1 from memberships where project_id = 'proj_scim_acme' \
                 and user_id = (select user_id from ee_scim_users where id = $1)",
                &[&bob_id],
            )
            .await
            .expect("membership")
            .len(),
        0
    );
    let actions: Vec<String> = client
        .query(AUDIT_ACTIONS_SQL, &[&ORG])
        .await
        .expect("audit")
        .iter()
        .map(|row| row.get("action"))
        .collect();
    for action in [
        "scim_group_created",
        "scim_group_updated",
        "scim_group_deleted",
    ] {
        assert!(
            actions.contains(&action.to_owned()),
            "{action}: {actions:?}"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn deprovisioning_ends_memberships_and_sessions_and_never_the_last_owner() {
    let (_database, url) = database(SEED).await;
    let router = app(state(&url, Arc::new(FakeTransport::new())));
    let (token, _) = new_token(&router, OWNER).await;
    let client = fr_db::connect(&url).await.expect("connection");

    // Alice already has an account (with a password and a session) before SCIM provisions her.
    let (status, alice, _) = scim(
        &router,
        &token,
        Method::POST,
        "/Users",
        Some(&json!({ "schemas": [USER], "userName": "alice@acme.test", "emails": [{ "value": "alice@acme.test", "primary": true }] })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{alice}");
    let alice_scim = alice["id"].as_str().expect("id").to_owned();
    let (status, group, _) = scim(
        &router,
        &token,
        Method::POST,
        "/Groups",
        Some(&json!({ "schemas": [GROUP], "displayName": "Engineering", "members": [{ "value": alice_scim }] })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{group}");
    async fn membership_role(client: &fr_db::Client) -> Option<String> {
        client
            .query_opt(
                "select role from memberships where project_id = 'proj_scim_acme' and user_id = 'usr_scim_alice'",
                &[],
            )
            .await
            .expect("membership")
            .map(|row| row.get::<_, String>("role"))
    }
    assert_eq!(membership_role(&client).await.as_deref(), Some("viewer"));
    let (status, _) = get(&router, "/auth/me", Some(ALICE)).await;
    assert_eq!(status, StatusCode::OK);

    // `active: false` ends both at once; the session is gone.
    let (status, off, _) = scim_with_headers(
        &router,
        &token,
        Method::PATCH,
        &format!("{BASE}/Users/{alice_scim}"),
        &[],
        Some(&json!({ "schemas": [PATCH], "Operations": [{ "op": "replace", "value": { "active": false } }] })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{off}");
    assert_eq!(off["active"], false);
    assert_eq!(membership_role(&client).await, None);
    let (status, _) = get(&router, "/auth/me", Some(ALICE)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    // Her own account and password stay.
    let verified: Option<chrono::DateTime<chrono::Utc>> = client
        .query_one(
            "select email_verified_at from users where id = 'usr_scim_alice'",
            &[],
        )
        .await
        .expect("account")
        .get(0);
    assert!(verified.is_some());

    // Reactivation restores the group-mapped access.
    let (_, on, _) = scim_with_headers(
        &router,
        &token,
        Method::PATCH,
        &format!("{BASE}/Users/{alice_scim}"),
        &[],
        Some(&json!({ "schemas": [PATCH], "Operations": [{ "op": "Replace", "path": "active", "value": "True" }] })),
    )
    .await;
    assert_eq!(on["active"], true);
    assert_eq!(membership_role(&client).await.as_deref(), Some("viewer"));

    // DELETE deprovisions and removes the SCIM resource; the group loses the member.
    let (status, body, _) = scim(
        &router,
        &token,
        Method::DELETE,
        &format!("/Users/{alice_scim}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(body, Value::Null);
    assert_eq!(membership_role(&client).await, None);
    let (status, _, _) = scim(
        &router,
        &token,
        Method::GET,
        &format!("/Users/{alice_scim}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (_, groups, _) = scim(&router, &token, Method::GET, "/Groups", None).await;
    assert_eq!(
        groups["Resources"][0]
            .get("members")
            .cloned()
            .unwrap_or(json!([])),
        json!([])
    );

    // The last owner of the organization can never be deactivated or deleted.
    let (status, owner, _) = scim(
        &router,
        &token,
        Method::POST,
        "/Users",
        Some(&json!({ "schemas": [USER], "userName": "owner@acme.test", "emails": [{ "value": "owner@acme.test" }] })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{owner}");
    let owner_id = owner["id"].as_str().expect("id").to_owned();
    let (status, refusal, _) = scim_with_headers(
        &router,
        &token,
        Method::PATCH,
        &format!("{BASE}/Users/{owner_id}"),
        &[],
        Some(&json!({ "schemas": [PATCH], "Operations": [{ "op": "replace", "value": { "active": false } }] })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(refusal["scimType"], "mutability");
    let (status, _, _) = scim(
        &router,
        &token,
        Method::DELETE,
        &format!("/Users/{owner_id}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = get(&router, "/auth/me", Some(OWNER)).await;
    assert_eq!(status, StatusCode::OK);

    // After the organization drops the domain, deactivation still works; reactivation needs it.
    let yan = create_user(&router, &token, "yan@acme.test").await;
    let yan_id = yan["id"].as_str().expect("id").to_owned();
    client
        .execute(
            "update ee_sso_domains set verified_at = null where domain = 'acme.test'",
            &[],
        )
        .await
        .expect("drop domain");
    let (status, _, _) = scim_with_headers(
        &router,
        &token,
        Method::PATCH,
        &format!("{BASE}/Users/{yan_id}"),
        &[],
        Some(&json!({ "schemas": [PATCH], "Operations": [{ "op": "replace", "value": { "active": false } }] })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, refusal, _) = scim_with_headers(
        &router,
        &token,
        Method::PATCH,
        &format!("{BASE}/Users/{yan_id}"),
        &[],
        Some(&json!({ "schemas": [PATCH], "Operations": [{ "op": "replace", "value": { "active": true } }] })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(refusal["scimType"], "invalidValue");

    let actions: Vec<String> = client
        .query(AUDIT_ACTIONS_SQL, &[&ORG])
        .await
        .expect("audit")
        .iter()
        .map(|row| row.get("action"))
        .collect();
    for action in [
        "scim_user_deactivated",
        "scim_user_reactivated",
        "scim_user_deleted",
    ] {
        assert!(
            actions.contains(&action.to_owned()),
            "{action}: {actions:?}"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unconfirmed_account_loses_its_password_when_scim_provisions_it() {
    let (_database, url) = database(SEED).await;
    let router = app(state(&url, Arc::new(FakeTransport::new())));
    let (token, _) = new_token(&router, OWNER).await;
    let client = fr_db::connect(&url).await.expect("connection");

    // Someone signed up with Bob's work address before the organization provisioned him; nobody
    // confirmed the inbox, so the provisioning takes the account over.
    client
        .execute(
            "insert into users (id, email, name, password_hash, email_verified_at) \
             values ('usr_scim_squatter', 'squatter@acme.test', 'Squat', 'pbkdf2$seed', null)",
            &[],
        )
        .await
        .expect("squatter");
    client
        .execute(
            "insert into sessions (id, user_id, expires_at) values ('sess_squatter', 'usr_scim_squatter', '2027-01-01T00:00:00Z')",
            &[],
        )
        .await
        .expect("session");

    let (status, created, _) = scim(
        &router,
        &token,
        Method::POST,
        "/Users",
        Some(&json!({ "schemas": [USER], "userName": "squatter@acme.test", "emails": [{ "value": "squatter@acme.test", "primary": true }] })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let row = client
        .query_one(
            "select password_hash, email_verified_at from users where email = 'squatter@acme.test'",
            &[],
        )
        .await
        .expect("account");
    assert_eq!(row.get::<_, Option<String>>("password_hash"), None);
    assert!(
        row.get::<_, Option<chrono::DateTime<chrono::Utc>>>("email_verified_at")
            .is_some()
    );
    assert_eq!(
        client
            .query(
                "select 1 from sessions where user_id = 'usr_scim_squatter'",
                &[]
            )
            .await
            .expect("sessions")
            .len(),
        0
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_token_last_use_moves_at_most_once_a_minute() {
    let (_database, url) = database(SEED).await;
    let transport = Arc::new(FakeTransport::new());
    let (token, token_id) = {
        let router = app(state_at(&url, transport.clone(), now()));
        new_token(&router, OWNER).await
    };
    async fn last_used(
        client: &fr_db::Client,
        token_id: &str,
    ) -> Option<chrono::DateTime<chrono::Utc>> {
        client
            .query_one(
                "select last_used_at from ee_scim_tokens where id = $1",
                &[&token_id],
            )
            .await
            .expect("token")
            .get("last_used_at")
    }
    let client = fr_db::connect(&url).await.expect("connection");

    let router = app(state_at(&url, transport.clone(), now()));
    let (status, _, _) = scim(&router, &token, Method::GET, "/Users", None).await;
    assert_eq!(status, StatusCode::OK);
    let first = last_used(&client, &token_id).await.expect("first use");
    assert_eq!(first, now());

    // 30 s later: inside the minute, left alone.
    let later = now() + chrono::Duration::seconds(30);
    let router = app(state_at(&url, transport.clone(), later));
    scim(&router, &token, Method::GET, "/Users", None).await;
    assert_eq!(last_used(&client, &token_id).await, Some(first));

    // 61 s later: recorded.
    let later = now() + chrono::Duration::seconds(61);
    let router = app(state_at(&url, transport.clone(), later));
    scim(&router, &token, Method::GET, "/Users", None).await;
    assert_eq!(last_used(&client, &token_id).await, Some(later));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_plan_and_the_licence_gate_the_routes() {
    let (_database, url) = database(SEED).await;
    // Cloud without an Enterprise plan: the token routes are a 403 naming the plan.
    let cloud = app(state_at(&url, Arc::new(FakeTransport::new()), now())
        .with_edition(fr_api::Edition::Cloud)
        .with_enterprise(Some(fr_api::EeConfig::cloud(fr_ee::plans::default_plans()))));
    let (status, body, _) = call(
        &cloud,
        Method::POST,
        &format!("/v2/organizations/{ORG}/scim/tokens"),
        &[("cookie", OWNER)],
        Some(&json!({ "name": "Okta" })),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["type"], "authorization_error");
    assert!(
        body["message"]
            .as_str()
            .unwrap_or_default()
            .starts_with("SCIM provisioning is part of Enterprise"),
        "{body}"
    );

    // A self-hosted licence without `scim`: the SCIM routes are not mounted.
    let licensed = app(
        state_at(&url, Arc::new(FakeTransport::new()), now()).with_enterprise(Some(
            fr_api::EeConfig::licensed(vec!["organizations".to_owned()]),
        )),
    );
    let (status, _, _) = scim_with_headers(
        &licensed,
        "rdscim_0000000000000000000000000000000000000000000000000000000000000000",
        Method::GET,
        &format!("{BASE}/Users"),
        &[],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bodies_larger_than_one_megabyte_are_refused() {
    let (_database, url) = database(SEED).await;
    let router = app(state(&url, Arc::new(FakeTransport::new())));
    let (token, _) = new_token(&router, OWNER).await;
    let big = json!({ "schemas": [USER], "userName": "big@acme.test", "title": "x".repeat(1024 * 1024 + 10) });
    let (status, body, _) = scim(&router, &token, Method::POST, "/Users", Some(&big)).await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(
        body,
        scim_error(413, "The request body is larger than 1 MB.", None)
    );
}
