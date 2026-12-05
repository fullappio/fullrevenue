#![recursion_limit = "512"]

//! The write side of the API v2 webhook routes against a real database: create (the signing secret
//! returned once), update (name/URL/Authorization/environment/filter/app/pause), delete, send a
//! `TEST` event and retry a delivery.
//!
//! It opens a temp SQLite file with the generated schema, seeds [`SEED`] (two projects, the auth
//! principals, every delivery status and two apps with distinct creation dates) and calls the axum
//! router with `tower::ServiceExt::oneshot`, exactly like the Worker adapter will.
//!
//! What it proves, against full-document golden JSON:
//! - create answers 201 with `webhookShape(row, true)` (the `whsec_` secret once, 16 base36
//!   characters after `wh_`), the row is stored exactly (name trimmed, `environment: null` →
//!   `"both"`, `event_types` upper case or SQL `NULL`, app checked in the project) and the follow-up
//!   read has no secret;
//! - update touches only the members sent (`null` clears, `environment: null` writes `"both"`,
//!   `event_types: []` clears the filter, `enabled: false` pauses), and a paused webhook answers
//!   422 on the test route;
//! - delete answers the `{object, id, deleted_at}` document and the webhook's deliveries cascade;
//! - the test route queues the purchase-shaped `TEST` event `queueTestDelivery` builds (oldest app
//!   of the project when the webhook names none, the named app's store otherwise, `SANDBOX` unless
//!   the webhook is production) and 201 with the pending delivery; a deleted app leaves `app_id`
//!   null and the store App Store;
//! - retry flips a delivery to pending at the request time without touching its attempts, attempt
//!   log or last answer, and a delivery a job run is sending under a live lease is a 409
//!   `resource_locked_error` with `retryable: true`;
//! - 400 validation (zod's first issue in shape order), 401s, 403s (viewer, member, a key without
//!   the scope), 404s (another project's webhook or delivery, an unknown id) and the app check.

use axum::Router;
use axum::body::Body;
use chrono::{DateTime, Utc};
use http::{Method, Request, StatusCode};
use serde_json::{Value, json};
use tower::ServiceExt;

use fr_api::AppState;

use fr_db::Executor;
use fr_test_support::{TestDb as TestDatabase, connect_ready};

/// The fixed request time: `2026-09-01T12:00:00.000Z`.
const NOW: &str = "2026-09-01T12:00:00Z";
const NOW_MS: i64 = 1_788_264_000_000;

/// The webhook fixture; also applied by hand to compare against the TypeScript server.
const SEED: &str = include_str!("sqlite/webhooks_seed.sql");

fn ts(value: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(value)
        .unwrap_or_else(|error| panic!("{value}: {error}"))
        .with_timezone(&Utc)
}

// ---- HTTP helpers ---------------------------------------------------------------------------

const ADMIN: Option<&str> = Some("fr_session=sess_hooks_admin");
const VIEWER: Option<&str> = Some("fr_session=sess_hooks_viewer");
const DEV: Option<&str> = Some("fr_session=sess_hooks_dev");
const MEMBER: Option<&str> = Some("fr_session=sess_hooks_member");
const OUTSIDER: Option<&str> = Some("fr_session=sess_hooks_outsider");

async fn call(
    router: &Router,
    method: Method,
    path: &str,
    cookie: Option<&str>,
    authorization: Option<&str>,
    body: Option<&str>,
) -> (StatusCode, Value) {
    let mut request = Request::builder().method(method).uri(path);
    if let Some(cookie) = cookie {
        request = request.header(http::header::COOKIE, cookie);
    }
    if let Some(authorization) = authorization {
        request = request.header(http::header::AUTHORIZATION, authorization);
    }
    let request = match body {
        Some(body) => request
            .header(http::header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_owned()))
            .unwrap(),
        None => request.body(Body::empty()).unwrap(),
    };
    let response = router.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
        .await
        .unwrap();
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or_else(|error| {
            panic!(
                "non-JSON body ({error}): {}",
                String::from_utf8_lossy(&bytes)
            )
        })
    };
    (status, body)
}

/// A JSON POST as the admin.
async fn post(router: &Router, path: &str, body: Value) -> (StatusCode, Value) {
    call(
        router,
        Method::POST,
        path,
        ADMIN,
        None,
        Some(&body.to_string()),
    )
    .await
}

fn path(project: &str, route: &str) -> String {
    format!("/v2/projects/{project}/{route}")
}

/// The v2 error document.
fn error(kind: &str, message: &str, param: Option<&str>, retryable: bool) -> Value {
    let mut body = json!({
        "object": "error",
        "type": kind,
        "message": message,
        "doc_url": format!("https://github.com/fullappio/fullrevenue/blob/main/apps/site-rust/static/docs/api/errors.md#{}", kind.replace('_', "-")),
        "retryable": retryable,
    });
    if let Some(param) = param {
        body["param"] = json!(param);
    }
    body
}

fn parameter(message: &str, param: &str) -> Value {
    error("parameter_error", message, Some(param), false)
}

/// `webhookShape` for a hook the test created.
fn webhook_doc(
    id: &str,
    name: &str,
    url: &str,
    environment: Value,
    event_types: Value,
    app_id: Value,
    created_at: i64,
) -> Value {
    json!({
        "object": "webhook_integration",
        "id": id,
        "project_id": "proj_hooks",
        "name": name,
        "url": url,
        "environment": environment,
        "event_types": event_types,
        "app_id": app_id,
        "created_at": created_at,
    })
}

fn assert_webhook_id(id: &str) {
    assert!(id.starts_with("wh_"), "{id}");
    assert_eq!(id.len(), 19, "{id}");
    assert!(
        id[3..]
            .bytes()
            .all(|byte| byte.is_ascii_digit() || byte.is_ascii_lowercase()),
        "{id}"
    );
}

fn assert_signing_secret(secret: &str) {
    assert!(secret.starts_with("whsec_"), "{secret}");
    assert_eq!(secret.len(), 54, "{secret}");
    assert!(
        secret[6..].bytes().all(|byte| byte.is_ascii_hexdigit()),
        "{secret}"
    );
}

// ---- The test -------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn webhook_writes_match_the_typescript() {
    let database = TestDatabase::start(SEED).await;
    let url = database.url();

    let client = connect_ready(&url).await;
    drop(client);

    let db = connect_ready(&url).await;
    let router = fr_api::router_with_state(AppState::with_clock(&url, ts(NOW)));
    let integrations = path("proj_hooks", "integrations/webhooks");

    // 1. Create: 201 with the secret once, the trimmed name, `null` spelled the same and the app
    //    checked in the project.
    let (status, created) = post(
        &router,
        &integrations,
        json!({
            "name": "  Billing hook  ",
            "url": "https://example.com/hooks/billing",
            "authorization_header": "Bearer zz",
            "environment": null,
            "event_types": ["initial_purchase", "paywall_impression"],
            "app_id": "app_hooks",
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let id = created["id"].as_str().expect("id").to_owned();
    let secret = created["signing_secret"]
        .as_str()
        .expect("secret")
        .to_owned();
    assert_webhook_id(&id);
    assert_signing_secret(&secret);
    assert_eq!(created, {
        let mut body = webhook_doc(
            &id,
            "Billing hook",
            "https://example.com/hooks/billing",
            Value::Null,
            json!(["initial_purchase", "paywall_impression"]),
            json!("app_hooks"),
            NOW_MS,
        );
        body["signing_secret"] = json!(secret);
        body
    });
    // The columns, including the ones the answer never shows.
    let row = db
        .query_one(
            "select name, url, authorization_header, signing_secret, environment, app_id, \
             event_types::text as event_types, enabled, consecutive_failures, last_error \
             from webhooks where id = $1",
            &[&id],
        )
        .await
        .expect("the created row");
    assert_eq!(row.get::<_, String>("name"), "Billing hook");
    assert_eq!(
        row.get::<_, String>("url"),
        "https://example.com/hooks/billing"
    );
    assert_eq!(
        row.get::<_, Option<String>>("authorization_header")
            .as_deref(),
        Some("Bearer zz")
    );
    assert_eq!(row.get::<_, String>("signing_secret"), secret);
    assert_eq!(row.get::<_, String>("environment"), "both");
    assert_eq!(
        row.get::<_, Option<String>>("app_id").as_deref(),
        Some("app_hooks")
    );
    assert_eq!(
        serde_json::from_str::<Value>(&row.get::<_, Option<String>>("event_types").unwrap())
            .unwrap(),
        json!(["INITIAL_PURCHASE", "PAYWALL_IMPRESSION"])
    );
    assert!(row.get::<_, bool>("enabled"));
    assert_eq!(row.get::<_, i32>("consecutive_failures"), 0);
    assert_eq!(row.get::<_, Option<String>>("last_error"), None);

    // The read that follows is the same document without the secret.
    let (status, detail) = call(
        &router,
        Method::GET,
        &format!("{integrations}/{id}"),
        ADMIN,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{detail}");
    let mut expected = created.clone();
    expected.as_object_mut().unwrap().remove("signing_secret");
    assert_eq!(detail, expected);

    // 2. A minimal create defaults every optional member.
    let (status, minimal) = post(
        &router,
        &integrations,
        json!({"name": "Minimal", "url": "http://localhost:9090/hook"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{minimal}");
    let minimal_id = minimal["id"].as_str().unwrap().to_owned();
    assert_webhook_id(&minimal_id);
    assert_ne!(minimal_id, id);
    assert_signing_secret(minimal["signing_secret"].as_str().unwrap());
    assert_ne!(minimal["signing_secret"], json!(secret));
    let mut minimal_expected = webhook_doc(
        &minimal_id,
        "Minimal",
        "http://localhost:9090/hook",
        Value::Null,
        json!([]),
        Value::Null,
        NOW_MS,
    );
    minimal_expected["signing_secret"] = minimal["signing_secret"].clone();
    assert_eq!(minimal, minimal_expected);

    // An explicit `[]` filter and a named environment; the column keeps `[]` as SQL NULL.
    let (status, sandbox) = post(
        &router,
        &integrations,
        json!({
            "name": "Sandbox hook", "url": "https://example.com/sandbox",
            "environment": "sandbox", "event_types": [], "app_id": null,
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{sandbox}");
    let sandbox_id = sandbox["id"].as_str().unwrap().to_owned();
    assert_eq!(sandbox["environment"], json!("sandbox"));
    assert_eq!(sandbox["event_types"], json!([]));
    let row = db
        .query_one(
            "select environment, event_types from webhooks where id = $1",
            &[&sandbox_id],
        )
        .await
        .unwrap();
    assert_eq!(row.get::<_, String>("environment"), "sandbox");
    assert_eq!(row.get::<_, Option<Value>>("event_types"), None);

    // Every accepted event type round-trips in lower case and is stored upper case.
    let all_types = [
        "initial_purchase",
        "renewal",
        "product_change",
        "cancellation",
        "billing_issue",
        "non_renewing_purchase",
        "uncancellation",
        "transfer",
        "subscription_paused",
        "expiration",
        "subscription_extended",
        "invoice_issuance",
        "temporary_entitlement_grant",
        "refund_reversed",
        "virtual_currency_transaction",
        "test",
        "experiment_enrollment",
        "purchase_redeemed",
        "subscriber_alias",
        "price_increase_consent_required",
        "price_increase_consent_approved",
        "funnel_viewed",
        "funnel_step_completed",
        "funnel_purchase",
        "paywall_impression",
        "paywall_close",
        "paywall_cancel",
        "paywall_exit_offer",
        "paywall_component_interacted",
        "paywall_purchase_initiated",
        "paywall_purchase_error",
    ];
    assert_eq!(all_types.len(), 31);
    let (status, every) = post(
        &router,
        &integrations,
        json!({
            "name": "Every event", "url": "https://example.com/every",
            "event_types": all_types,
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{every}");
    assert_eq!(every["event_types"], json!(all_types));

    // 3. Validation: zod's first issue, in the shape's order, with its parameter path.
    for (body, expected) in [
        (json!({}), parameter("name: Required", "name")),
        (json!({"name": "x"}), parameter("url: Required", "url")),
        (
            json!({"name": "   ", "url": "https://a"}),
            parameter("name: String must contain at least 1 character(s)", "name"),
        ),
        (
            json!({"name": "x".repeat(256), "url": "https://a"}),
            parameter("name: String must contain at most 255 character(s)", "name"),
        ),
        (
            json!({"name": null, "url": "https://a"}),
            parameter("name: Expected string, received null", "name"),
        ),
        (
            json!({"name": "x", "url": "nope"}),
            parameter("url: Invalid url", "url"),
        ),
        (
            json!({"name": "x", "url": "ftp://example.com"}),
            parameter("url: must be an http(s) URL", "url"),
        ),
        (
            json!({"name": "x", "url": format!("https://example.com/{}", "a".repeat(2048))}),
            parameter("url: is too long", "url"),
        ),
        (
            json!({"name": "x", "url": "https://a", "environment": "prod"}),
            parameter(
                "environment: Invalid enum value. Expected 'production' | 'sandbox', received 'prod'",
                "environment",
            ),
        ),
        (
            json!({"name": "x", "url": "https://a", "event_types": "test"}),
            parameter(
                "event_types: Expected array, received string",
                "event_types",
            ),
        ),
        (
            json!({"name": "x", "url": "https://a", "event_types": ["nope"]}),
            parameter(
                "event_types.0: Invalid enum value. Expected 'initial_purchase' | 'renewal' | \
                 'product_change' | 'cancellation' | 'billing_issue' | 'non_renewing_purchase' | \
                 'uncancellation' | 'transfer' | 'subscription_paused' | 'expiration' | \
                 'subscription_extended' | 'invoice_issuance' | 'temporary_entitlement_grant' | \
                 'refund_reversed' | 'virtual_currency_transaction' | 'test' | \
                 'experiment_enrollment' | 'purchase_redeemed' | 'subscriber_alias' | \
                 'price_increase_consent_required' | 'price_increase_consent_approved' | \
                 'funnel_viewed' | 'funnel_step_completed' | 'funnel_purchase' | \
                 'paywall_impression' | 'paywall_close' | 'paywall_cancel' | 'paywall_exit_offer' | \
                 'paywall_component_interacted' | 'paywall_purchase_initiated' | \
                 'paywall_purchase_error', received 'nope'",
                "event_types.0",
            ),
        ),
        (
            json!({"name": "x", "url": "https://a", "app_id": ""}),
            parameter(
                "app_id: String must contain at least 1 character(s)",
                "app_id",
            ),
        ),
        (
            json!({"name": "x", "url": "https://a", "app_id": "app_missing"}),
            parameter("app_id does not match an app in this project.", "app_id"),
        ),
        (
            json!({"name": "x", "url": "https://a", "authorization_header": "x".repeat(2049)}),
            parameter(
                "authorization_header: String must contain at most 2048 character(s)",
                "authorization_header",
            ),
        ),
    ] {
        let (status, answer) = post(&router, &integrations, body.clone()).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}: {answer}");
        assert_eq!(answer, expected, "{body}");
    }
    // A non-object body has no parameter, and a malformed one is `invalid_request`.
    for (raw, expected) in [
        (
            "[]".to_owned(),
            error(
                "parameter_error",
                "Expected object, received array",
                None,
                false,
            ),
        ),
        (
            "null".to_owned(),
            error(
                "parameter_error",
                "Expected object, received null",
                None,
                false,
            ),
        ),
        (
            "{".to_owned(),
            error(
                "invalid_request",
                "The request body is not valid JSON.",
                None,
                false,
            ),
        ),
    ] {
        let (status, answer) = call(
            &router,
            Method::POST,
            &integrations,
            ADMIN,
            None,
            Some(&raw),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{raw}: {answer}");
        assert_eq!(answer, expected, "{raw}");
    }

    // 4. Auth: the write scope only; a missing/expired session is a 401, a viewer, a member and a
    //    read-only key a 403, another project a 404.
    let body = json!({"name": "Denied", "url": "https://example.com/denied"}).to_string();
    for (cookie, expected) in [
        (None, StatusCode::UNAUTHORIZED),
        (Some("fr_session=unknown"), StatusCode::UNAUTHORIZED),
        (
            Some("fr_session=sess_hooks_expired"),
            StatusCode::UNAUTHORIZED,
        ),
        (VIEWER, StatusCode::FORBIDDEN),
        (MEMBER, StatusCode::FORBIDDEN),
        (
            Some("fr_session=sess_hooks_outsider"),
            StatusCode::NOT_FOUND,
        ),
    ] {
        let (status, answer) = call(
            &router,
            Method::POST,
            &integrations,
            cookie,
            None,
            Some(&body),
        )
        .await;
        assert_eq!(status, expected, "{cookie:?}: {answer}");
    }
    let (status, answer) = call(
        &router,
        Method::POST,
        &integrations,
        None,
        Some("Bearer sk_hooks_read"),
        Some(&body),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
    assert_eq!(
        answer,
        error(
            "authorization_error",
            "This API key is missing the permission(s): \
             project_configuration:integrations:read_write.",
            None,
            false,
        )
    );
    for (cookie, authorization) in [
        (DEV, None),
        (None, Some("Bearer sk_hooks_write")),
        (None, Some("Bearer sk_hooks_all")),
    ] {
        let (status, answer) = call(
            &router,
            Method::POST,
            &integrations,
            cookie,
            authorization,
            Some(&body),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::CREATED,
            "{cookie:?} {authorization:?}: {answer}"
        );
    }
    // A key bound to another project cannot write here (404 before any body is read).
    let (status, answer) = call(
        &router,
        Method::POST,
        &integrations,
        None,
        Some("Bearer sk_hooks_other"),
        Some(&body),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{answer}");
    assert_eq!(answer["message"], json!("Project not found."));

    // 5. Update: only the members sent change; `null` clears; `[]` clears the filter; the secret is
    //    never in an update's answer.
    let (status, updated) = post(
        &router,
        &format!("{integrations}/{id}"),
        json!({
            "name": "Renamed",
            "url": "https://example.com/v2",
            "authorization_header": null,
            "environment": "production",
            "event_types": [],
            "app_id": null,
            "enabled": false,
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{updated}");
    assert_eq!(
        updated,
        webhook_doc(
            &id,
            "Renamed",
            "https://example.com/v2",
            json!("production"),
            json!([]),
            Value::Null,
            NOW_MS,
        )
    );
    assert!(updated.get("signing_secret").is_none(), "{updated}");
    let row = db
        .query_one(
            "select name, url, authorization_header, environment, app_id, event_types, \
             enabled from webhooks where id = $1",
            &[&id],
        )
        .await
        .unwrap();
    assert_eq!(row.get::<_, String>("name"), "Renamed");
    assert_eq!(row.get::<_, String>("url"), "https://example.com/v2");
    assert_eq!(row.get::<_, Option<String>>("authorization_header"), None);
    assert_eq!(row.get::<_, String>("environment"), "production");
    assert_eq!(row.get::<_, Option<String>>("app_id"), None);
    assert_eq!(row.get::<_, Option<Value>>("event_types"), None);
    assert!(!row.get::<_, bool>("enabled"));

    // The pause switch reads back in the states list.
    let (status, states) = call(
        &router,
        Method::GET,
        &path("proj_hooks", "webhooks"),
        ADMIN,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{states}");
    let state = states["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["id"] == json!(id))
        .expect("the paused hook in the states");
    assert_eq!(
        state,
        &json!({"object": "webhook_state", "id": id, "enabled": false})
    );

    // A paused webhook refuses a test event with the exact 422.
    let (status, answer) = call(
        &router,
        Method::POST,
        &format!("{integrations}/{id}/test"),
        ADMIN,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{answer}");
    assert_eq!(
        answer,
        error(
            "unprocessable_entity_error",
            "Deliveries to this webhook are paused. Turn them on to send a test event.",
            Some("enabled"),
            false,
        )
    );

    // `environment: null` on update writes "both"; a name is trimmed.
    let (status, answer) = post(
        &router,
        &format!("{integrations}/{id}"),
        json!({"environment": null, "name": "  Renamed  "}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["environment"], Value::Null);
    assert_eq!(answer["name"], json!("Renamed"));
    // An update that names no member is the TypeScript's Drizzle throw: the generic 500.
    for body in [json!({}), json!({"extra": 1})] {
        let (status, unchanged) =
            post(&router, &format!("{integrations}/{id}"), body.clone()).await;
        assert_eq!(
            status,
            StatusCode::INTERNAL_SERVER_ERROR,
            "{body}: {unchanged}"
        );
        assert_eq!(
            unchanged,
            error(
                "server_error",
                "There was an internal server error.",
                None,
                true,
            ),
            "{body}"
        );
    }
    let (status, invalid) = post(
        &router,
        &format!("{integrations}/{id}"),
        json!({"url": "nope", "enabled": "yes"}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{invalid}");
    assert_eq!(invalid, parameter("url: Invalid url", "url"));
    let (status, invalid) = post(
        &router,
        &format!("{integrations}/{id}"),
        json!({"app_id": "app_missing"}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{invalid}");
    assert_eq!(
        invalid,
        parameter("app_id does not match an app in this project.", "app_id")
    );
    for route in [
        format!("{integrations}/wh_missing"),
        path("proj_hooks", "integrations/webhooks/wh_other"),
    ] {
        let (status, answer) = post(&router, &route, json!({"enabled": true})).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{route}: {answer}");
        assert_eq!(
            answer,
            error(
                "resource_missing",
                "Webhook integration not found.",
                None,
                false,
            )
        );
    }
    let (status, answer) = call(
        &router,
        Method::POST,
        &format!("{integrations}/{id}"),
        VIEWER,
        None,
        Some("{}"),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");

    // Re-enable and pin the environment back to production, then the test event queues.
    let (status, answer) = post(
        &router,
        &format!("{integrations}/{id}"),
        json!({"enabled": true, "environment": "production"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["environment"], json!("production"));

    // 6. Send test: the purchase-shaped TEST event for the project's oldest app, signed and queued
    //    like any delivery, as a 201.
    let (status, tested) = call(
        &router,
        Method::POST,
        &format!("{integrations}/{id}/test"),
        ADMIN,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{tested}");
    assert_eq!(tested["object"], json!("webhook_delivery"));
    assert_eq!(tested["webhook_integration_id"], json!(id));
    assert_eq!(tested["event_type"], json!("TEST"));
    assert_eq!(tested["status"], json!("pending"));
    assert_eq!(tested["attempts"], json!(0));
    assert_eq!(tested["next_attempt_at"], json!(NOW_MS));
    assert_eq!(tested["response_status"], Value::Null);
    assert_eq!(tested["response_ms"], Value::Null);
    assert_eq!(tested["last_error"], Value::Null);
    assert_eq!(tested["created_at"], json!(NOW_MS));
    let delivery_id = tested["id"].as_str().unwrap().to_owned();
    assert_eq!(delivery_id.len(), 36, "{delivery_id}");
    let event_id = tested["event_id"].as_str().unwrap().to_owned();
    assert_eq!(event_id.len(), 36, "{event_id}");
    assert_eq!(event_id, event_id.to_uppercase(), "{event_id}");

    let event = db
        .query_one(
            "select type, environment, app_id, payload::text as payload, event_timestamp_ms \
             from events where id = $1",
            &[&event_id],
        )
        .await
        .expect("the test event");
    assert_eq!(event.get::<_, String>("type"), "TEST");
    // The hook is production after the update above.
    assert_eq!(event.get::<_, String>("environment"), "production");
    assert_eq!(
        event.get::<_, Option<String>>("app_id").as_deref(),
        Some("app_hooks_old")
    );
    assert_eq!(event.get::<_, i64>("event_timestamp_ms"), NOW_MS);
    let payload: Value =
        serde_json::from_str(&event.get::<_, String>("payload")).expect("payload JSON");
    assert_eq!(payload["api_version"], json!("1.0"));
    let body = &payload["event"];
    assert_eq!(body["id"], json!(event_id));
    assert_eq!(body["type"], json!("TEST"));
    assert_eq!(body["event_timestamp_ms"], json!(NOW_MS));
    assert_eq!(body["purchased_at_ms"], json!(NOW_MS));
    assert_eq!(body["expiration_at_ms"], json!(NOW_MS + 30 * 86_400_000));
    assert_eq!(body["app_id"], json!("app_hooks_old"));
    assert_eq!(body["environment"], json!("PRODUCTION"));
    assert_eq!(body["store"], json!("APP_STORE"));
    assert_eq!(body["product_id"], json!("test_product"));
    assert_eq!(body["period_type"], json!("NORMAL"));
    assert_eq!(body["transaction_id"], json!("test_transaction_id"));
    assert_eq!(
        body["original_transaction_id"],
        json!("test_original_transaction_id")
    );
    assert_eq!(body["country_code"], json!("US"));
    assert_eq!(body["currency"], json!("USD"));
    assert_eq!(body["price"], json!(0));
    assert_eq!(body["price_in_purchased_currency"], json!(0));
    assert_eq!(body["takehome_percentage"], json!(1));
    assert_eq!(body["tax_percentage"], json!(0));
    assert_eq!(body["commission_percentage"], json!(0));
    assert_eq!(body["is_family_share"], json!(false));
    assert_eq!(body["subscriber_attributes"], json!({}));
    assert_eq!(body["entitlement_id"], Value::Null);
    assert_eq!(body["entitlement_ids"], Value::Null);
    assert_eq!(body["presented_offering_id"], Value::Null);
    assert_eq!(body["offer_code"], Value::Null);
    let user = body["app_user_id"].as_str().unwrap();
    assert!(user.starts_with("$RCAnonymousID:"), "{user}");
    assert_eq!(user.len(), "$RCAnonymousID:".len() + 32, "{user}");
    assert_eq!(body["original_app_user_id"], json!(user));
    assert_eq!(body["aliases"], json!([user]));

    // The delivery is in the log and the drawer shows the exact body to send.
    let (status, log) = call(
        &router,
        Method::GET,
        &path("proj_hooks", &format!("webhooks/{id}/deliveries")),
        ADMIN,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{log}");
    let first = &log["items"][0];
    assert_eq!(first["id"], json!(delivery_id));
    assert_eq!(first["event_id"], json!(event_id));
    assert_eq!(first["event_type"], json!("TEST"));
    assert_eq!(first["status"], json!("pending"));
    let (status, drawer) = call(
        &router,
        Method::GET,
        &path(
            "proj_hooks",
            &format!("webhooks/{id}/deliveries/{delivery_id}"),
        ),
        ADMIN,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{drawer}");
    assert_eq!(drawer["request"]["method"], json!("POST"));
    assert_eq!(drawer["request"]["url"], json!("https://example.com/v2"));
    assert_eq!(
        drawer["request"]["headers"],
        json!([
            {"name": "Content-Type", "value": "application/json"},
            {"name": "User-Agent", "value": "FullRevenue-Webhooks/1.0"},
            {"name": "X-RevenueCat-Webhook-Signature", "value": "t=<unix seconds>,v1=<HMAC-SHA256 of t.body>"}
        ])
    );
    let sent: Value = serde_json::from_str(drawer["request"]["body"].as_str().unwrap()).unwrap();
    assert_eq!(sent, payload);
    assert_eq!(drawer["attempt_log"], json!([]));

    // A hook pinned to a Test Store app stamps that app's store; a paused one is refused.
    let (_, pinned) = post(
        &router,
        &integrations,
        json!({
            "name": "Pinned", "url": "https://example.com/pinned",
            "app_id": "app_hooks",
        }),
    )
    .await;
    let pinned_id = pinned["id"].as_str().unwrap().to_owned();
    let (status, pinned_test) = call(
        &router,
        Method::POST,
        &format!("{integrations}/{pinned_id}/test"),
        ADMIN,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{pinned_test}");
    let pinned_event = pinned_test["event_id"].as_str().unwrap();
    let payload = db
        .query_one(
            "select payload::text as payload from events where id = $1",
            &[&pinned_event],
        )
        .await
        .unwrap();
    let payload: Value = serde_json::from_str(&payload.get::<_, String>("payload")).unwrap();
    assert_eq!(payload["event"]["app_id"], json!("app_hooks"));
    assert_eq!(payload["event"]["store"], json!("TEST_STORE"));
    // `environment: both` is SANDBOX in an event, like `queueTestDelivery`.
    assert_eq!(payload["event"]["environment"], json!("SANDBOX"));

    // A named app deleted since leaves `app_id` null and the store App Store.
    db.execute("delete from apps where id = 'app_hooks'", &[])
        .await
        .expect("delete the pinned app");
    let (status, orphan_test) = call(
        &router,
        Method::POST,
        &format!("{integrations}/{pinned_id}/test"),
        ADMIN,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{orphan_test}");
    let orphan_event = orphan_test["event_id"].as_str().unwrap();
    let payload = db
        .query_one(
            "select payload::text as payload from events where id = $1",
            &[&orphan_event],
        )
        .await
        .unwrap();
    let payload: Value = serde_json::from_str(&payload.get::<_, String>("payload")).unwrap();
    assert_eq!(payload["event"]["app_id"], Value::Null);
    assert_eq!(payload["event"]["store"], json!("APP_STORE"));

    for route in [
        format!("{integrations}/wh_missing/test"),
        path("proj_hooks", "integrations/webhooks/wh_other/test"),
    ] {
        let (status, answer) = call(&router, Method::POST, &route, ADMIN, None, None).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{route}: {answer}");
        assert_eq!(
            answer,
            error(
                "resource_missing",
                "Webhook integration not found.",
                None,
                false,
            )
        );
    }
    let (status, answer) = call(
        &router,
        Method::POST,
        &format!("{integrations}/wh_beta/test"),
        ADMIN,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{answer}");

    // 7. Retry: queue it now, keep every attempt so far, and refuse a live lease with the 409.
    let (status, retried) = call(
        &router,
        Method::POST,
        &path("proj_hooks", "webhooks/wh_alpha/deliveries/dlv_01/retry"),
        ADMIN,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{retried}");
    assert_eq!(
        retried,
        json!({
            "object": "webhook_delivery", "id": "dlv_01", "webhook_integration_id": "wh_alpha",
            "event_id": "evt_01", "event_type": "INITIAL_PURCHASE", "status": "pending",
            "attempts": 1, "next_attempt_at": NOW_MS, "response_status": 200,
            "response_ms": 120, "last_error": null, "created_at": 1_925_337_600_000i64
        })
    );
    let row = db
        .query_one(
            "select status, attempts, next_attempt_at, response_status, response_ms, last_error, \
             attempt_log::text as attempt_log from webhook_deliveries where id = 'dlv_01'",
            &[],
        )
        .await
        .unwrap();
    assert_eq!(row.get::<_, String>("status"), "pending");
    assert_eq!(row.get::<_, i32>("attempts"), 1);
    assert_eq!(row.get::<_, DateTime<Utc>>("next_attempt_at"), ts(NOW));
    assert_eq!(row.get::<_, Option<i32>>("response_status"), Some(200));
    assert_eq!(row.get::<_, Option<i32>>("response_ms"), Some(120));
    let attempt_log: Value = serde_json::from_str(&row.get::<_, String>("attempt_log")).unwrap();
    assert_eq!(attempt_log.as_array().unwrap().len(), 1);

    // The failed delivery keeps its last error and answer status.
    let (status, retried) = call(
        &router,
        Method::POST,
        &path("proj_hooks", "webhooks/wh_alpha/deliveries/dlv_02/retry"),
        ADMIN,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{retried}");
    assert_eq!(retried["status"], json!("pending"));
    assert_eq!(retried["attempts"], json!(6));
    assert_eq!(retried["response_status"], json!(500));
    assert_eq!(retried["last_error"], json!("HTTP 500"));

    // A delivery a job run is sending under a live lease is locked (retryable, unlike other 4xx).
    let (status, locked) = call(
        &router,
        Method::POST,
        &path("proj_hooks", "webhooks/wh_alpha/deliveries/dlv_04/retry"),
        ADMIN,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{locked}");
    assert_eq!(
        locked,
        error(
            "resource_locked_error",
            "This delivery is being sent right now. Try again in a minute.",
            None,
            true,
        )
    );
    // The lease row was not touched.
    let row = db
        .query_one(
            "select status from webhook_deliveries where id = 'dlv_04'",
            &[],
        )
        .await
        .unwrap();
    assert_eq!(row.get::<_, String>("status"), "sending");

    // A delivery of a sibling webhook, an unknown delivery and another project's delivery are 404s.
    for (project, route) in [
        ("proj_hooks", "webhooks/wh_alpha/deliveries/dlv_b1/retry"),
        ("proj_hooks", "webhooks/wh_alpha/deliveries/nope/retry"),
    ] {
        let (status, answer) = call(
            &router,
            Method::POST,
            &path(project, route),
            ADMIN,
            None,
            None,
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{route}: {answer}");
        assert_eq!(
            answer,
            error(
                "resource_missing",
                "Webhook delivery not found.",
                None,
                false
            )
        );
    }
    let (status, answer) = call(
        &router,
        Method::POST,
        &path("proj_hooks", "webhooks/wh_other/deliveries/dlv_other/retry"),
        ADMIN,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{answer}");
    assert_eq!(
        answer,
        error(
            "resource_missing",
            "Webhook integration not found.",
            None,
            false,
        )
    );
    // The outsider owns proj_other: the same call succeeds there.
    let (status, answer) = call(
        &router,
        Method::POST,
        &path("proj_other", "webhooks/wh_other/deliveries/dlv_other/retry"),
        OUTSIDER,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["status"], json!("pending"));
    assert_eq!(answer["event_type"], json!("INITIAL_PURCHASE"));
    // Retry writes take read_write: a viewer and a read key are refused.
    for (cookie, authorization) in [(VIEWER, None), (None, Some("Bearer sk_hooks_read"))] {
        let (status, answer) = call(
            &router,
            Method::POST,
            &path("proj_hooks", "webhooks/wh_alpha/deliveries/dlv_01/retry"),
            cookie,
            authorization,
            None,
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{cookie:?}: {answer}");
    }
    let (status, _) = call(
        &router,
        Method::POST,
        &path("proj_hooks", "webhooks/wh_alpha/deliveries/dlv_01/retry"),
        None,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // 8. Delete: the document, the 404 afterwards, the deliveries cascade and the states update.
    let (status, deleted) = call(
        &router,
        Method::DELETE,
        &format!("{integrations}/{minimal_id}"),
        ADMIN,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{deleted}");
    assert_eq!(
        deleted,
        json!({
            "object": "webhook_integration",
            "id": minimal_id,
            "deleted_at": NOW_MS,
        })
    );
    let (status, answer) = call(
        &router,
        Method::GET,
        &format!("{integrations}/{minimal_id}"),
        ADMIN,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{answer}");
    // wh_beta has two deliveries: deleting it removes them (the foreign key cascades).
    let (status, deleted) = call(
        &router,
        Method::DELETE,
        &format!("{integrations}/wh_beta"),
        DEV,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{deleted}");
    assert_eq!(deleted["id"], json!("wh_beta"));
    let count = db
        .query_one(
            "select count(*) as n from webhook_deliveries where webhook_id = 'wh_beta'",
            &[],
        )
        .await
        .unwrap();
    assert_eq!(count.get::<_, i64>("n"), 0);
    let count = db
        .query_one(
            "select count(*) as n from webhooks where id = 'wh_beta'",
            &[],
        )
        .await
        .unwrap();
    assert_eq!(count.get::<_, i64>("n"), 0);
    // Unknown and another project's hook are 404s; a viewer cannot delete.
    for route in [
        format!("{integrations}/wh_missing"),
        path("proj_hooks", "integrations/webhooks/wh_other"),
    ] {
        let (status, answer) = call(&router, Method::DELETE, &route, ADMIN, None, None).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{route}: {answer}");
    }
    let (status, _) = call(
        &router,
        Method::DELETE,
        &format!("{integrations}/{pinned_id}"),
        VIEWER,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    // The plain-text (no cast) list still shows the created hooks.
    let (status, list) = call(&router, Method::GET, &integrations, ADMIN, None, None).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    let ids: Vec<&str> = list["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["id"].as_str().unwrap())
        .collect();
    assert!(ids.contains(&id.as_str()), "{ids:?}");
    assert!(ids.contains(&sandbox_id.as_str()), "{ids:?}");
    assert!(ids.contains(&pinned_id.as_str()), "{ids:?}");
    assert!(!ids.contains(&minimal_id.as_str()), "{ids:?}");
    assert!(!ids.contains(&"wh_beta"), "{ids:?}");
}
