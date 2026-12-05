#![recursion_limit = "512"]

//! Integrations, the project Auth providers and the app sub-resources against a real database.
//!
//! It opens a temp SQLite file with the generated schema, seeds
//! [`SEED`](integrations_auth_seed.sql) and calls the axum router with
//! `tower::ServiceExt::oneshot`, exactly like the Worker adapter.
//!
//! What it proves, against full-document assertions:
//! - `GET …/integrations/catalog`: the 36 entries in `INTEGRATIONS` order, the fields the dashboard
//!   draws, one page, and the scope/role refusals;
//! - partners: create (the secret is sealed and never returned), list with `?type=`, detail, update
//!   (settings merge, `enabled` clears the failure counters), delete; the test event's `TEST`
//!   payload and queued delivery; the delivery log's Viewer redaction; retry and replay;
//! - every validation message (unknown keys, bad types, unknown settings, required settings, the
//!   Slack URL guard, an app of another project) and 401/403/404;
//! - project Auth: settings merge, provider create/update/delete with derived Firebase columns,
//!   the token test's `valid:false` answers (nothing stored), the identity list/detail (balances)
//!   and delete (its sign-in session goes);
//! - app sub-resources: `POST …/apps/{id}` (credentials merge), `POST …/authenticate` (`frat_`),
//!   `GET …/store_settings` (never a secret) and `GET …/store_products`' unsupported-store answer.
//!
//! Fixed clock: `2026-09-01T12:00:00Z`.

use axum::Router;
use axum::body::Body;
use chrono::{DateTime, Utc};
use http::{Method, Request, StatusCode};
use serde_json::{Value, json};
use tower::ServiceExt;

use fr_api::{AppState, Edition};
use fr_db::Client;
use fr_db::Executor;

use fr_test_support::{TestDb as TestDatabase, connect_ready};

const NOW: &str = "2026-09-01T12:00:00Z";
/// The stored integration as one JSON document. SQLite spells `json_build_object` as `json_object`,
/// and wraps a JSON text column in `json(…)` so it nests as an object/array instead of a string.
const INTEGRATION_STORED_SQL: &str = "select json_object('kind', kind, 'name', name, \
     'environment', environment, 'event_types', json(event_types), 'settings', json(settings), \
     'secrets_prefix', substr(secrets, 1, 5), 'hints', json(secret_hints)) \
     from integrations where id = $1";
/// The SDK authentication row as one JSON document.
const SUBSCRIBER_TOKEN_STORED_SQL: &str = "select json_object('app_id', app_id, \
     'app_user_id', app_user_id, 'expires_at', expires_at) \
     from subscriber_tokens where project_id = $1";
const SEED: &str = include_str!("sqlite/integrations_auth_seed.sql");

fn ts(value: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(value)
        .unwrap_or_else(|error| panic!("{value}: {error}"))
        .with_timezone(&Utc)
}

fn ms(value: &str) -> i64 {
    ts(value).timestamp_millis()
}

// ---- HTTP helpers ---------------------------------------------------------------------------

async fn call(
    router: &Router,
    method: Method,
    path: &str,
    cookie: Option<&str>,
    body: Option<&Value>,
) -> (StatusCode, Value) {
    let mut request = Request::builder().method(method).uri(path);
    if let Some(cookie) = cookie {
        request = request.header(http::header::COOKIE, cookie);
    }
    let body = match body {
        Some(body) => {
            request = request.header(http::header::CONTENT_TYPE, "application/json");
            Body::from(serde_json::to_vec(body).unwrap())
        }
        None => Body::empty(),
    };
    let response = router
        .clone()
        .oneshot(request.body(body).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
        .await
        .unwrap();
    let parsed = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).expect("JSON body")
    };
    (status, parsed)
}

async fn get(router: &Router, path: &str, cookie: Option<&str>) -> (StatusCode, Value) {
    call(router, Method::GET, path, cookie, None).await
}

async fn post(
    router: &Router,
    path: &str,
    cookie: Option<&str>,
    body: Value,
) -> (StatusCode, Value) {
    call(router, Method::POST, path, cookie, Some(&body)).await
}

async fn delete(router: &Router, path: &str, cookie: Option<&str>) -> (StatusCode, Value) {
    call(router, Method::DELETE, path, cookie, None).await
}

const ADMIN: Option<&str> = Some("fr_session=sess_int_admin");
const DEVELOPER: Option<&str> = Some("fr_session=sess_int_dev");
const VIEWER: Option<&str> = Some("fr_session=sess_int_viewer");
const MEMBER: Option<&str> = Some("fr_session=sess_int_member");

fn path(project: &str, route: &str) -> String {
    format!("/v2/projects/{project}/{route}")
}

fn error_body(kind: &str, message: &str, status: StatusCode) -> Value {
    json!({
        "object": "error",
        "type": kind,
        "message": message,
        "doc_url": format!("https://github.com/fullappio/fullrevenue/blob/main/apps/site-rust/static/docs/api/errors.md#{}", kind.replace('_', "-")),
        "retryable": status.is_server_error(),
    })
}

fn with_param(mut body: Value, param: &str) -> Value {
    body["param"] = json!(param);
    body
}

async fn count(client: &Client, sql: &str, value: &str) -> i64 {
    client
        .query_one(sql, &[&value])
        .await
        .expect("count")
        .get(0)
}

// ---- The test -------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn integrations_auth_and_app_subresources_match_the_typescript() {
    let database = TestDatabase::start(SEED).await;
    let url = database.url();
    let client = connect_ready(&url).await;
    let router = fr_api::router_with_state(AppState::with_clock(&url, ts(NOW)));
    let cloud =
        fr_api::router_with_state(AppState::with_clock(&url, ts(NOW)).with_edition(Edition::Cloud));

    // ---- 1. The catalogue -------------------------------------------------------------------
    let (status, body) = get(&router, &path("proj_int", "integrations/catalog"), ADMIN).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["object"], json!("list"));
    assert_eq!(body["next_page"], Value::Null);
    assert_eq!(
        body["url"],
        json!("/v2/projects/proj_int/integrations/catalog")
    );
    let items = body["items"].as_array().unwrap();
    assert_eq!(items.len(), 36);
    assert_eq!(items[0]["object"], json!("integration_type"));
    assert_eq!(items[0]["type"], json!("slack"));
    assert_eq!(items[0]["default_environment"], json!("production"));
    assert_eq!(items[0]["event_names"], json!(false));
    assert_eq!(items[0]["connection"], json!(false));
    assert_eq!(items[0]["api"], json!("documented"));
    assert_eq!(
        items[0]["docs_url"],
        json!(
            "https://github.com/fullappio/fullrevenue/blob/main/apps/site-rust/static/docs/guides/integrations.md#slack"
        )
    );
    assert_eq!(items[0]["fields"][0]["key"], json!("webhook_url"));
    assert_eq!(items[0]["fields"][0]["type"], json!("secret"));
    assert_eq!(items[0]["fields"][0]["required"], json!(true));
    assert_eq!(items[35]["type"], json!("zendesk"));
    assert_eq!(items[35]["connection"], json!(true));
    // A Store-agnostic catalogue entry: Amplitude defaults to both environments.
    let amplitude = items
        .iter()
        .find(|item| item["type"] == json!("amplitude"))
        .unwrap();
    assert_eq!(amplitude["default_environment"], Value::Null);

    let (status, body) = get(&router, &path("proj_int", "integrations/catalog"), None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(
        body,
        error_body(
            "authentication_error",
            "Missing API key. Send Authorization: Bearer <secret key>.",
            StatusCode::UNAUTHORIZED
        )
    );
    let (status, body) = get(
        &router,
        &path("proj_int_other", "integrations/catalog"),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(
        body,
        error_body(
            "resource_missing",
            "Project not found.",
            StatusCode::NOT_FOUND
        )
    );
    let (status, body) = get(&router, &path("proj_int", "integrations/catalog"), MEMBER).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["type"], json!("authorization_error"));

    // ---- 2. Partner validation --------------------------------------------------------------
    let partners = path("proj_int", "integrations/partners");
    let (status, body) = post(&router, &partners, ADMIN, json!({})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(
        body["message"]
            .as_str()
            .unwrap()
            .starts_with("type: Required")
    );
    assert_eq!(body["param"], json!("type"));

    let (status, body) = post(&router, &partners, ADMIN, json!({ "type": "nope" })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["param"], json!("type"));
    assert!(
        body["message"]
            .as_str()
            .unwrap()
            .contains("received 'nope'")
    );

    let (status, body) = post(
        &router,
        &partners,
        ADMIN,
        json!({ "type": "slack", "extra": 1 }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body["message"],
        json!("Unrecognized key(s) in object: 'extra'")
    );

    // A required secret is missing.
    let (status, body) = post(&router, &partners, ADMIN, json!({ "type": "slack" })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body,
        with_param(
            error_body(
                "parameter_error",
                "settings.webhook_url: Incoming webhook URL is required for Slack.",
                StatusCode::BAD_REQUEST
            ),
            "settings.webhook_url"
        )
    );

    // The Slack URL guard (self-hosted: http only for localhost).
    let (status, body) = post(
        &router,
        &partners,
        ADMIN,
        json!({ "type": "slack", "settings": { "webhook_url": "http://hooks.slack.com/x" } }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body["message"],
        json!("settings.webhook_url: must be an https URL.")
    );

    let (status, body) = post(
        &router,
        &partners,
        ADMIN,
        json!({ "type": "slack", "settings": { "nope": "x", "webhook_url": "https://hooks.slack.com/x" } }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body["message"],
        json!("settings.nope: Slack has no setting nope.")
    );

    let (status, body) = post(
        &router,
        &partners,
        ADMIN,
        json!({ "type": "slack", "app_id": "app_int_other", "settings": { "webhook_url": "https://hooks.slack.com/x" } }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body["message"],
        json!("app_id does not match an app in this project.")
    );

    let (status, body) = post(
        &router,
        &path("proj_int_other", "integrations/partners"),
        Some("fr_session=sess_int_outsider"),
        json!({ "type": "slack" }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

    // ---- 3. Create a partner ----------------------------------------------------------------
    let (status, created) = post(
        &router,
        &partners,
        ADMIN,
        json!({
            "type": "slack",
            "name": "  Purchases  ",
            "environment": null,
            "event_types": ["initial_purchase", "renewal"],
            "settings": { "webhook_url": " https://hooks.slack.com/services/T/B/X " },
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    assert_eq!(created["object"], json!("integration"));
    assert_eq!(created["type"], json!("slack"));
    assert_eq!(created["name"], json!("Purchases"));
    assert_eq!(created["enabled"], json!(true));
    assert_eq!(created["environment"], Value::Null);
    assert_eq!(created["app_id"], Value::Null);
    assert_eq!(
        created["event_types"],
        json!(["initial_purchase", "renewal"])
    );
    assert_eq!(created["settings"], json!({}));
    assert_eq!(
        created["secrets"],
        json!({ "webhook_url": { "configured": true, "hint": "hooks.slack.com/…/B/X" } })
    );
    assert_eq!(created["event_names"], json!({}));
    assert_eq!(
        created["status"],
        json!({ "last_delivered_at": null, "last_error": null, "consecutive_failures": 0, "failed_deliveries_in_row": 0 })
    );
    assert_eq!(created["created_at"], json!(ms(NOW)));
    assert_eq!(created["updated_at"], json!(ms(NOW)));
    let integration_id = created["id"].as_str().unwrap().to_owned();
    assert!(integration_id.starts_with("intg_"));
    assert_eq!(integration_id.len(), "intg_".len() + 14);

    let stored: Value = client
        .query_one(INTEGRATION_STORED_SQL, &[&integration_id])
        .await
        .unwrap()
        .get(0);
    assert_eq!(stored["kind"], json!("slack"));
    assert_eq!(stored["environment"], json!("both"));
    assert_eq!(
        stored["event_types"],
        json!(["INITIAL_PURCHASE", "RENEWAL"])
    );
    // This harness has no encryption key, so the map is stored base64 (`plain:`); a server with one
    // stores `v1:`. Either way the column never holds the URL in clear.
    assert_eq!(stored["secrets_prefix"], json!("plain"));

    // A second integration for the list filter and the other-scope reads.
    let (status, second) = post(
        &router,
        &partners,
        DEVELOPER,
        json!({ "type": "posthog", "settings": { "api_key": "phc_1234567890" } }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{second}");
    assert_eq!(second["name"], json!("PostHog"));
    assert_eq!(second["enabled"], json!(true));
    assert_eq!(second["environment"], Value::Null);
    assert_eq!(
        second["secrets"]["api_key"],
        json!({ "configured": true, "hint": "••••7890" })
    );
    assert_eq!(second["settings"], json!({}));
    let second_id = second["id"].as_str().unwrap().to_owned();

    let (status, body) = get(&router, &format!("{partners}?type=posthog"), VIEWER).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["items"].as_array().unwrap().len(), 1);
    assert_eq!(body["items"][0]["id"], json!(second_id));
    let (status, body) = get(&router, &partners, VIEWER).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["items"].as_array().unwrap().len(), 2);
    // Creation order: the partner with the same created_at sorts by id.
    let ids: Vec<&str> = body["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["id"].as_str().unwrap())
        .collect();
    let mut sorted = ids.clone();
    sorted.sort_unstable();
    assert_eq!(ids, sorted);

    let (status, body) = get(
        &router,
        &path(
            "proj_int",
            &format!("integrations/partners/{integration_id}"),
        ),
        VIEWER,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["id"], json!(integration_id));
    let (status, body) = get(
        &router,
        &path("proj_int", "integrations/partners/intg_missing"),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(
        body,
        error_body(
            "resource_missing",
            "Integration not found.",
            StatusCode::NOT_FOUND
        )
    );

    // ---- 4. Update --------------------------------------------------------------------------
    let integration_path = path(
        "proj_int",
        &format!("integrations/partners/{integration_id}"),
    );
    let (status, body) = post(&router, &integration_path, ADMIN, json!({ "status": 1 })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body["message"],
        json!("Unrecognized key(s) in object: 'status'")
    );
    let (status, body) = post(
        &router,
        &integration_path,
        ADMIN,
        json!({ "environment": "sandbox", "event_types": [] }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["name"], json!("Purchases"));
    assert_eq!(body["environment"], json!("sandbox"));
    assert_eq!(body["event_types"], json!([]));
    assert_eq!(body["updated_at"], json!(ms(NOW)));

    // The failure counters reset when the partner is turned back on.
    client
        .execute(
            "update integrations set enabled = false, consecutive_failures = 4, \
             failed_deliveries_in_row = 7, last_error = 'boom' where id = $1",
            &[&integration_id],
        )
        .await
        .unwrap();
    let (status, body) = post(
        &router,
        &integration_path,
        ADMIN,
        json!({ "enabled": true }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["enabled"], json!(true));
    assert_eq!(
        body["status"],
        json!({ "last_delivered_at": null, "last_error": "boom", "consecutive_failures": 0, "failed_deliveries_in_row": 0 })
    );

    // ---- 5. Test event, deliveries, retry and replay ----------------------------------------
    let test_path = format!("{integration_path}/test");
    let (status, body) = post(&router, &test_path, ADMIN, json!({ "nope": 1 })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body["message"],
        json!("Unrecognized key(s) in object: 'nope'")
    );
    let (status, body) = post(
        &router,
        &test_path,
        ADMIN,
        json!({ "app_user_id": "nobody" }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body["message"],
        json!("app_user_id does not match a customer in this project.")
    );

    let (status, delivery) = post(
        &router,
        &test_path,
        ADMIN,
        json!({ "app_user_id": "buyer-1", "product_id": "pro_monthly" }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{delivery}");
    assert_eq!(delivery["object"], json!("integration_delivery"));
    assert_eq!(delivery["integration_id"], json!(integration_id));
    assert_eq!(delivery["event_type"], json!("TEST"));
    assert_eq!(delivery["status"], json!("pending"));
    assert_eq!(delivery["attempts"], json!(0));
    assert_eq!(delivery["next_attempt_at"], json!(ms(NOW)));
    assert_eq!(delivery["created_at"], json!(ms(NOW)));
    assert_eq!(delivery["request_body"], Value::Null);
    let delivery_id = delivery["id"].as_str().unwrap().to_owned();
    let event_id = delivery["event_id"].as_str().unwrap().to_owned();

    let payload: Value = client
        .query_one("select payload from events where id = $1", &[&event_id])
        .await
        .unwrap()
        .get(0);
    assert_eq!(payload["api_version"], json!("1.0"));
    let event = &payload["event"];
    assert_eq!(event["type"], json!("TEST"));
    assert_eq!(event["app_user_id"], json!("buyer-1"));
    assert_eq!(event["original_app_user_id"], json!("buyer-1"));
    assert_eq!(event["event_timestamp_ms"], json!(ms(NOW)));
    // No app is named, so the project's oldest non-Test-Store app (the Stripe one) is used.
    assert_eq!(event["store"], json!("STRIPE"));
    assert_eq!(event["environment"], json!("SANDBOX"));
    assert_eq!(event["product_id"], json!("pro_monthly"));
    assert_eq!(
        event["subscriber_attributes"]["email"],
        json!({ "value": "buyer@example.com", "updated_at_ms": 1770000000000i64 })
    );
    assert_eq!(
        payload["event"]["aliases"],
        json!(["buyer-1", "buyer-1-old"])
    );

    // A paused integration refuses a test.
    client
        .execute(
            "update integrations set enabled = false where id = $1",
            &[&integration_id],
        )
        .await
        .unwrap();
    let (status, body) = post(&router, &test_path, ADMIN, json!({})).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        body,
        with_param(
            error_body(
                "unprocessable_entity_error",
                "This integration is turned off. Turn it on to send a test event.",
                StatusCode::UNPROCESSABLE_ENTITY
            ),
            "enabled"
        )
    );
    client
        .execute(
            "update integrations set enabled = true where id = $1",
            &[&integration_id],
        )
        .await
        .unwrap();

    // The delivery log: newest first, a Viewer sees no bodies.
    let deliveries_path = format!("{integration_path}/deliveries");
    client
        .execute(
            "update integration_deliveries set request_body = '{\"secret\":\"x\"}', \
             response_body = 'ok' where id = $1",
            &[&delivery_id],
        )
        .await
        .unwrap();
    let (status, body) = get(&router, &deliveries_path, VIEWER).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["items"][0]["id"], json!(delivery_id));
    assert_eq!(body["items"][0]["request_body"], Value::Null);
    assert_eq!(body["items"][0]["response_body"], Value::Null);
    let (status, body) = get(&router, &deliveries_path, ADMIN).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body["items"][0]["request_body"],
        json!("{\"secret\":\"x\"}")
    );

    let (status, body) = get(&router, &format!("{deliveries_path}?status=nope"), ADMIN).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body["message"],
        json!("status must be pending, delivered, failed, skipped or held.")
    );
    let (status, body) = get(
        &router,
        &format!("{deliveries_path}?starting_after=nope"),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body["message"],
        json!("starting_after does not match a delivery of this integration.")
    );
    let (status, body) = get(
        &router,
        &format!("{deliveries_path}?status=delivered"),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["items"], json!([]));

    // One delivery's drawer needs read_write (a Viewer gets 403) and carries the cURL.
    let detail_path = format!("{deliveries_path}/{delivery_id}");
    let (status, body) = get(&router, &detail_path, VIEWER).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["type"], json!("authorization_error"));
    let (status, body) = get(&router, &detail_path, ADMIN).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["attempt_log"], json!([]));
    assert_eq!(body["attempt_log_kept_days"], json!(30));
    assert_eq!(body["curl"], Value::Null);
    let (status, _) = get(&router, &format!("{deliveries_path}/nope"), ADMIN).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Retry queues it again; a delivery a run is sending under a live lease is a 409.
    let retry_path = format!("{detail_path}/retry");
    let (status, body) = post(&router, &retry_path, ADMIN, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["status"], json!("pending"));
    client
        .execute(
            "update integration_deliveries set status = 'sending', next_attempt_at = $2 where id = $1",
            &[&delivery_id, &ts("2026-09-02T00:00:00Z")],
        )
        .await
        .unwrap();
    let (status, body) = post(&router, &retry_path, ADMIN, json!({})).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(
        body,
        json!({
            "object": "error",
            "type": "resource_locked_error",
            "message": "This delivery is being sent right now. Try again in a minute.",
            "doc_url": "https://github.com/fullappio/fullrevenue/blob/main/apps/site-rust/static/docs/api/errors.md#resource-locked-error",
            "retryable": true,
        })
    );

    // Replay: `failed` by default, `skipped` on request, `failed_and_skipped` both.
    client
        .execute(
            "update integration_deliveries set status = 'failed', attempts = 3 where id = $1",
            &[&delivery_id],
        )
        .await
        .unwrap();
    let replay_path = format!("{integration_path}/actions/replay");
    let (status, body) = post(&router, &replay_path, ADMIN, json!({ "status": "skipped" })).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({ "object": "integration_replay", "integration_id": integration_id, "statuses": ["skipped"], "queued": 0 })
    );
    let (status, body) = post(
        &router,
        &replay_path,
        ADMIN,
        json!({ "status": "failed_and_skipped", "since": ms("2026-08-01T00:00:00Z"), "until": ms("2026-09-02T00:00:00Z") }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["statuses"], json!(["failed", "skipped"]));
    assert_eq!(body["queued"], json!(1));
    let status_after: String = client
        .query_one(
            "select status from integration_deliveries where id = $1",
            &[&delivery_id],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(status_after, "pending");
    let (status, body) = post(&router, &replay_path, ADMIN, json!({ "status": "nope" })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(
        body["message"]
            .as_str()
            .unwrap()
            .starts_with("status: Invalid enum value.")
    );

    // ---- 6. Delete --------------------------------------------------------------------------
    let (status, body) = delete(&router, &integration_path, ADMIN).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body,
        json!({ "object": "integration", "id": integration_id, "deleted_at": ms(NOW) })
    );
    assert_eq!(
        count(
            &client,
            "select count(*) from integrations where id = $1",
            &integration_id
        )
        .await,
        0
    );
    assert_eq!(
        count(
            &client,
            "select count(*) from integration_deliveries where integration_id = $1",
            &integration_id
        )
        .await,
        0
    );
    let (status, body) = delete(&router, &integration_path, ADMIN).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["message"], json!("Integration not found."));

    // ---- 7. Project Auth: settings ----------------------------------------------------------
    let settings_path = path("proj_int", "auth/settings");
    let (status, body) = get(&router, &settings_path, VIEWER).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({ "object": "auth_settings", "enabled": false, "allow_anonymous": false })
    );
    let (status, body) = post(
        &router,
        &settings_path,
        ADMIN,
        json!({ "enabled": true, "extra": 1 }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({ "object": "auth_settings", "enabled": true, "allow_anonymous": false })
    );
    let (status, body) = post(
        &router,
        &settings_path,
        ADMIN,
        json!({ "allow_anonymous": true }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body,
        json!({ "object": "auth_settings", "enabled": true, "allow_anonymous": true })
    );
    let stored: Value = client
        .query_one(
            "select auth_settings from projects where id = 'proj_int'",
            &[],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(stored, json!({ "enabled": true, "allow_anonymous": true }));
    let (status, body) = post(
        &router,
        &settings_path,
        DEVELOPER,
        json!({ "enabled": "yes" }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body["message"],
        json!("enabled: Expected boolean, received string")
    );

    // ---- 8. Providers -----------------------------------------------------------------------
    let providers_path = path("proj_int", "auth/providers");
    let (status, body) = get(&router, &providers_path, VIEWER).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["items"].as_array().unwrap().len(), 2);
    let firebase = body["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["kind"] == json!("firebase"))
        .unwrap();
    assert_eq!(
        firebase["jwks_url"],
        json!(
            "https://www.googleapis.com/service_accounts/v1/jwk/securetoken@system.gserviceaccount.com"
        )
    );
    assert_eq!(firebase["jwks_source"], json!("firebase"));
    assert_eq!(firebase["audiences"], json!(["scanner-1a2b3"]));
    let oidc = body["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["kind"] == json!("oidc"))
        .unwrap();
    assert_eq!(oidc["jwks_source"], json!("configured"));
    assert_eq!(oidc["created_at"], json!(ms("2026-04-01T00:00:01Z")));
    assert_eq!(oidc["updated_at"], json!(ms("2026-04-02T00:00:01Z")));

    let (status, body) = post(&router, &providers_path, ADMIN, json!({})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["message"], json!("kind: Required"));

    let (status, body) = post(
        &router,
        &providers_path,
        ADMIN,
        json!({ "kind": "firebase" }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body,
        with_param(
            error_body(
                "parameter_error",
                "firebase_project_id is required for a Firebase provider.",
                StatusCode::BAD_REQUEST
            ),
            "firebase_project_id"
        )
    );

    let (status, body) = post(
        &router,
        &providers_path,
        ADMIN,
        json!({ "kind": "oidc", "issuer": "https://idp.example", "audiences": [] }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body["message"],
        json!("audiences needs at least one client ID your app's tokens are issued to.")
    );
    // Self-hosted servers may call their own network: plain http is accepted there, refused on Cloud
    // (the same provider is re-tried against the Cloud router in step 16).
    let (status, self_hosted) = post(
        &router,
        &providers_path,
        ADMIN,
        json!({ "kind": "oidc", "issuer": "http://idp.example", "audiences": ["a"] }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{self_hosted}");
    assert_eq!(self_hosted["issuer"], json!("http://idp.example"));
    assert_eq!(self_hosted["name"], json!("idp.example"));
    assert_eq!(self_hosted["jwks_source"], json!("discovery"));
    let (status, _) = delete(
        &router,
        &path(
            "proj_int",
            &format!("auth/providers/{}", self_hosted["id"].as_str().unwrap()),
        ),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (status, created) = post(
        &router,
        &providers_path,
        ADMIN,
        json!({ "kind": "firebase", "firebase_project_id": "scanner-9z8y7", "name": "  Scanner FB  " }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    assert_eq!(created["object"], json!("auth_provider"));
    assert_eq!(created["kind"], json!("firebase"));
    assert_eq!(created["name"], json!("Scanner FB"));
    assert_eq!(
        created["issuer"],
        json!("https://securetoken.google.com/scanner-9z8y7")
    );
    assert_eq!(created["audiences"], json!(["scanner-9z8y7"]));
    assert_eq!(created["firebase_project_id"], json!("scanner-9z8y7"));
    assert_eq!(created["app_user_id_claim"], json!("sub"));
    assert_eq!(created["app_user_id_prefix"], json!(""));
    assert_eq!(created["enabled"], json!(true));
    let provider_id = created["id"].as_str().unwrap().to_owned();
    assert!(provider_id.starts_with("idp"));

    let provider_path = path("proj_int", &format!("auth/providers/{provider_id}"));
    let (status, body) = post(
        &router,
        &provider_path,
        ADMIN,
        json!({ "app_user_id_claim": "email", "app_user_id_prefix": "fb:", "enabled": false }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["app_user_id_claim"], json!("email"));
    assert_eq!(body["app_user_id_prefix"], json!("fb:"));
    assert_eq!(body["enabled"], json!(false));
    // `kind` is stripped on an update, not refused.
    let (status, body) = post(
        &router,
        &provider_path,
        ADMIN,
        json!({ "kind": "nope", "name": "Scanner" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["name"], json!("Scanner"));
    assert_eq!(body["kind"], json!("firebase"));

    // ---- 9. Token test ----------------------------------------------------------------------
    let test_path = format!("{provider_path}/actions/test");
    let (status, body) = post(&router, &test_path, VIEWER, json!({})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["message"], json!("id_token: Required"));
    let (status, body) = post(
        &router,
        &test_path,
        VIEWER,
        json!({ "id_token": "not-a-jwt" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({
            "object": "auth_token_test",
            "valid": false,
            "subject": null,
            "app_user_id": null,
            "linked": false,
            "claims": null,
            "error": "The ID token is not a JWT.",
        })
    );
    let header = base64url(br#"{"alg":"HS256","kid":"k"}"#);
    let (status, body) = post(
        &router,
        &test_path,
        VIEWER,
        json!({ "id_token": format!("{header}.e30.c2ln") }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body["error"],
        json!("ID tokens signed with \"HS256\" are not accepted.")
    );
    let after = count(
        &client,
        "select count(*) from identity_links where provider_id = $1",
        &provider_id,
    )
    .await;
    assert_eq!(after, 0);

    // ---- 9b. A valid ID token: signature, claims and the linked identity ---------------------
    {
        use rsa::pkcs1v15::SigningKey;
        use rsa::signature::{SignatureEncoding, Signer};
        use rsa::traits::PublicKeyParts;
        use sha2::Sha256;

        struct FakeJwks(String);

        impl fr_api::SsoTransport for FakeJwks {
            fn send<'a>(&'a self, request: fr_api::SsoHttpRequest) -> fr_api::SsoFuture<'a> {
                let body = self.0.clone();
                Box::pin(async move {
                    assert_eq!(request.url, "https://issuer.example/.well-known/jwks.json");
                    Ok(fr_api::SsoHttpResponse::new(200, body))
                })
            }
        }

        let mut rng = rand::thread_rng();
        let private = rsa::RsaPrivateKey::new(&mut rng, 2048).expect("RSA key");
        let n = base64url(&private.n().to_bytes_be());
        let e = base64url(&private.e().to_bytes_be());
        let jwks = json!({ "keys": [{ "kty": "RSA", "kid": "k1", "alg": "RS256", "use": "sig", "n": n, "e": e }] })
            .to_string();
        let tokens = fr_api::router_with_state(
            AppState::with_clock(&url, ts(NOW))
                .with_sso_transport(std::sync::Arc::new(FakeJwks(jwks))),
        );
        let header = base64url(br#"{"alg":"RS256","kid":"k1","typ":"JWT"}"#);
        let payload = base64url(
            json!({
                "iss": "https://issuer.example",
                "aud": "client-1",
                "sub": "sub-2",
                "exp": ts(NOW).timestamp() + 600,
                "iat": ts(NOW).timestamp(),
                "email": "buyer@example.com",
                "email_verified": true,
            })
            .to_string()
            .as_bytes(),
        );
        let signing_input = format!("{header}.{payload}");
        let signature = SigningKey::<Sha256>::new(private)
            .sign(signing_input.as_bytes())
            .to_bytes();
        let token = format!("{signing_input}.{}", base64url(&signature));
        let (status, body) = post(
            &tokens,
            &path("proj_int", "auth/providers/idp_int_oidc/actions/test"),
            VIEWER,
            json!({ "id_token": token }),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["valid"], json!(true));
        assert_eq!(body["subject"], json!("sub-2"));
        assert_eq!(body["app_user_id"], json!("buyer-2"));
        assert_eq!(body["linked"], json!(true));
        assert_eq!(body["error"], Value::Null);
        assert_eq!(body["claims"]["iss"], json!("https://issuer.example"));
        assert_eq!(body["claims"]["aud"], json!("client-1"));
        // The answer keeps the identity claims and the mapped one only (`email` is not listed).
        assert_eq!(body["claims"]["email"], Value::Null);
        assert_eq!(body["claims"]["email_verified"], json!(true));
        // The stream nobody writes to is untouched: the test stores no identity.
        assert_eq!(
            count(
                &client,
                "select count(*) from identity_links where provider_id = $1 and subject = 'sub-2'",
                "idp_int_oidc"
            )
            .await,
            1
        );
    }

    // ---- 10. Identities ---------------------------------------------------------------------
    let identities_path = path("proj_int", "auth/identities");
    let (status, body) = get(&router, &identities_path, VIEWER).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["items"].as_array().unwrap().len(), 2);
    assert_eq!(body["items"][0]["subject"], json!("sub-1"));
    assert_eq!(body["items"][0]["logins"], json!(3));
    assert_eq!(body["items"][1]["subject"], json!("sub-2"));
    let (status, body) = get(
        &router,
        &format!("{identities_path}?app_user_id=buyer-2"),
        VIEWER,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["items"].as_array().unwrap().len(), 1);
    assert_eq!(body["items"][0]["subject"], json!("sub-2"));

    let identity_path = path("proj_int", "auth/identities/idp_int_oidc/sub-1");
    let (status, body) = get(&router, &identity_path, VIEWER).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({
            "object": "auth_identity",
            "provider_id": "idp_int_oidc",
            "subject": "sub-1",
            "app_user_id": "buyer-1",
            "logins": 3,
            "last_login_at": ms("2026-05-02T00:00:00Z"),
            "created_at": ms("2026-05-01T00:00:00Z"),
            "customer_id": "buyer-1",
            "active_entitlements": [],
            "virtual_currencies": {
                "gems": { "balance": 40, "name": "Gems", "code": "gems" }
            },
        })
    );
    let (status, body) = get(
        &router,
        &path("proj_int", "auth/identities/idp_int_oidc/nope"),
        VIEWER,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["message"], json!("Identity not found."));

    // Deleting an identity ends its sign-in sessions.
    assert_eq!(
        count(
            &client,
            "select count(*) from identity_sessions where id = 'idsess_int_one' and project_id = $1",
            "proj_int"
        )
        .await,
        1
    );
    let (status, body) = delete(&router, &identity_path, ADMIN).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({
            "object": "auth_identity",
            "provider_id": "idp_int_oidc",
            "subject": "sub-1",
            "deleted_at": ms(NOW),
        })
    );
    assert_eq!(
        count(
            &client,
            "select count(*) from identity_links where provider_id = 'idp_int_oidc' and subject = $1",
            "sub-1"
        )
        .await,
        0
    );
    assert_eq!(
        count(
            &client,
            "select count(*) from identity_sessions where id = 'idsess_int_one' and project_id = $1",
            "proj_int"
        )
        .await,
        0
    );
    let (status, body) = delete(
        &router,
        &path("proj_int", "auth/identities/idp_int_oidc/sub-1"),
        VIEWER,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["type"], json!("authorization_error"));

    // ---- 11. Delete a provider --------------------------------------------------------------
    let (status, body) = delete(&router, &provider_path, ADMIN).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({ "object": "auth_provider", "id": provider_id, "deleted_at": ms(NOW) })
    );
    let (status, body) = delete(&router, &provider_path, ADMIN).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["message"], json!("Auth provider not found."));

    // ---- 12. App update ---------------------------------------------------------------------
    let app_path = path("proj_int", "apps/app_int_test");
    let (status, body) = post(
        &router,
        &app_path,
        ADMIN,
        json!({ "stripe": { "stripe_account_id": "acct_1" } }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body["message"],
        json!("stripe details can only be sent for stripe apps.")
    );
    // `test_store` is not a member of `AppUpdate`: its details are stripped, not refused.
    let (status, body) = post(
        &router,
        &app_path,
        ADMIN,
        json!({ "name": "  Scanner Test 2  ", "test_store": { "track_new_purchases": true } }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["object"], json!("app"));
    assert_eq!(body["name"], json!("Scanner Test 2"));
    assert_eq!(body["id"], json!("app_int_test"));
    let credentials: Value = client
        .query_one(
            "select credentials from apps where id = 'app_int_test'",
            &[],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(credentials, json!({}));

    // A non-secret credential merges in; null clears one, and the next tick checks the app again.
    let stripe_path = path("proj_int", "apps/app_int_stripe");
    let (status, body) = post(
        &router,
        &stripe_path,
        ADMIN,
        json!({ "stripe": { "track_new_purchases": true, "app_user_id_source": "customer_id" } }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let credentials: Value = client
        .query_one(
            "select credentials from apps where id = 'app_int_stripe'",
            &[],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(
        credentials,
        json!({
            "stripe_account_id": "acct_1",
            "track_new_purchases": true,
            "app_user_id_source": "customer_id",
        })
    );
    let checked: Option<DateTime<Utc>> = client
        .query_one(
            "select credentials_checked_at from apps where id = 'app_int_stripe'",
            &[],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(checked, None);
    let (status, body) = post(&router, &app_path, ADMIN, json!({ "name": "" })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body["message"],
        json!("name: String must contain at least 1 character(s)")
    );

    // ---- 13. Authenticate -------------------------------------------------------------------
    let auth_path = format!("{app_path}/authenticate");
    let (status, body) = post(&router, &auth_path, ADMIN, json!({})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["message"], json!("app_user_id: Required"));
    let (status, body) = post(
        &router,
        &auth_path,
        ADMIN,
        json!({ "app_user_id": "buyer-1" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["object"], json!("authentication"));
    let token = body["access_token"].as_str().unwrap();
    assert!(token.starts_with("frat_"));
    assert_eq!(token.len(), "frat_".len() + 64);
    assert_eq!(body["expires_at"], json!(ms("2026-09-01T13:00:00Z")));
    let stored: Value = client
        .query_one(SUBSCRIBER_TOKEN_STORED_SQL, &[&"proj_int"])
        .await
        .unwrap()
        .get(0);
    assert_eq!(stored["app_id"], json!("app_int_test"));
    assert_eq!(stored["app_user_id"], json!("buyer-1"));

    // ---- 14. Store settings -----------------------------------------------------------------
    let (status, body) = get(&router, &format!("{app_path}/store_settings"), VIEWER).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["object"], json!("app_store_settings"));
    assert_eq!(body["app_id"], json!("app_int_test"));
    assert_eq!(body["type"], json!("test_store"));
    // The request has no Host to derive an origin from in this harness.
    assert_eq!(body["api_origin"], json!(""));
    assert_eq!(body["notification_url"], Value::Null);
    assert_eq!(body["notification_forward_url"], Value::Null);
    assert_eq!(body["track_new_purchases"], json!(false));
    assert_eq!(body["allow_unsigned_receipts"], json!(false));
    assert_eq!(body["notification_status"], json!("waiting"));
    assert_eq!(body["last_forward"], Value::Null);
    assert_eq!(body["sample_apps"].as_array().unwrap().len(), 5);
    assert_eq!(body["sample_apps"][0]["platform"], json!("ios"));
    assert_eq!(
        body["credentials"]["stripe_secret_key"]["configured"],
        json!(false)
    );
    assert_eq!(
        body["credentials"]["paddle_api_key"]["configured"],
        json!(false)
    );
    assert_eq!(body["stripe"], Value::Null);
    assert_eq!(body["paddle"], Value::Null);
    assert_eq!(body["roku"], Value::Null);
    assert_eq!(body["galaxy"], Value::Null);
    assert_eq!(body["small_business_program"], Value::Null);

    // A Stripe app's view: its non-secret settings, never the key.
    let (status, body) = get(
        &router,
        &path("proj_int", "apps/app_int_stripe/store_settings"),
        VIEWER,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["type"], json!("stripe"));
    assert_eq!(
        body["notification_url"],
        json!("/v1/notifications/stripe/app_int_stripe")
    );
    assert_eq!(body["stripe"]["stripe_account_id"], json!("acct_1"));
    assert_eq!(body["stripe"]["app_user_id_source"], json!("customer_id"));
    assert_eq!(body["stripe"]["register_on"], json!("invoice_paid"));
    assert_eq!(body["stripe"]["configured"], json!(false));
    assert_eq!(body["stripe"]["connection"], Value::Null);
    assert_eq!(body["stripe"]["mode"], Value::Null);

    // ---- 15. Store products -----------------------------------------------------------------
    let products_path = format!("{app_path}/store_products");
    let (status, body) = get(&router, &products_path, VIEWER).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(
        body,
        error_body(
            "unprocessable_entity_error",
            "Test Store products exist only in FullRevenue. Create them with New product.",
            StatusCode::UNPROCESSABLE_ENTITY
        )
    );
    let (status, body) = get(
        &router,
        &path("proj_int", "apps/app_int_stripe/store_products"),
        VIEWER,
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        body["message"],
        json!(
            "Importing from Stripe needs the app's restricted key with the \"Products\" permission set to Read (it covers products and prices). Add it in the app's settings."
        )
    );
    let (status, body) = get(
        &router,
        &path("proj_int", "apps/app_missing/store_settings"),
        VIEWER,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["message"], json!("App not found."));

    // ---- 16. The Cloud outbound guard refuses a private address ------------------------------
    let (status, body) = post(
        &cloud,
        &partners,
        ADMIN,
        json!({ "type": "slack", "settings": { "webhook_url": "https://127.0.0.1/hook" } }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        body["message"],
        json!("settings.webhook_url: points at a private network address.")
    );
    let (status, body) = post(
        &cloud,
        &path("proj_int", "auth/providers"),
        ADMIN,
        json!({ "kind": "oidc", "issuer": "http://idp.example", "audiences": ["a"] }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["message"], json!("issuer must be an https URL."));

    // An expired session and a missing cookie are the same 401.
    let (status, _) = get(
        &router,
        &path("proj_int", "integrations/catalog"),
        Some("fr_session=sess_int_expired"),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

fn base64url(bytes: &[u8]) -> String {
    use base64::Engine as _;
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}
