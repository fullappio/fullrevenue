#![recursion_limit = "512"]

//! The read-only API v2 webhook routes against a real database:
//! `GET /v2/projects/{project_id}/webhooks` (the delivery switch states),
//! `GET …/integrations/webhooks` and `…/integrations/webhooks/{id}` (the webhook objects; the exact
//! TypeScript route for one webhook), `GET …/webhooks/{webhook_id}/deliveries` and
//! `…/webhooks/{webhook_id}/deliveries/{delivery_id}`.
//!
//! It opens a temp SQLite file with the generated schema, seeds [`SEED`] (two projects, three
//! webhooks, every delivery status, two deliveries sharing a `created_at`, paywall and non-paywall
//! events, the auth principals) and calls the axum router with `tower::ServiceExt::oneshot`,
//! exactly like the Worker adapter will.
//!
//! What it proves, against full-document golden JSON:
//! - the states list: `{object:"webhook_state", id, enabled}`, creation order, and that
//!   `limit`/`starting_after` are ignored (the TypeScript answers one page, `next_page: null`);
//! - the webhook objects: `environment: null` for both, lowercase `event_types`, no
//!   `signing_secret` on a read, pagination with a `next_page` that keeps the query;
//! - the delivery log: the `webhook_delivery` shape, `sending` reading as `pending`,
//!   `next_attempt_at` only for pending and sending, status/paywall filters, `(created_at, id)`
//!   keyset pagination and the `limit` clamp;
//! - one delivery: the exact request (masked Authorization, the stored body), the cURL command,
//!   every attempt and `attempt_log_kept_days`;
//! - 400s (bad status, bad paywall_events, unknown cursor), 404s (a webhook or delivery of another
//!   project, a sibling webhook's delivery), 401s, 403s (viewer, member, a key without the scope)
//!   and the project membership check.

use axum::Router;
use axum::body::Body;
use chrono::{DateTime, Utc};
use http::{Request, StatusCode};
use serde_json::{Value, json};
use tower::ServiceExt;

use fr_api::AppState;

use fr_test_support::{TestDb as TestDatabase, connect_ready};

/// The fixed request time: `2026-09-01T12:00:00.000Z`.
const NOW: &str = "2026-09-01T12:00:00Z";

/// The webhook fixture; also applied by hand to compare against the TypeScript server.
const SEED: &str = include_str!("sqlite/webhooks_seed.sql");

/// The delivery body exactly as the server returns it. SQLite keeps the seeded text, key order
/// included; the TypeScript's Postgres stores `payload` as `jsonb`, whose text form re-sorts an
/// object's keys, so the two differ in key order only.
const DL_02_BODY: &str = "{\"api_version\":\"1.0\",\"event\":{\"id\":\"evt_02\",\"type\":\"RENEWAL\",\"event_timestamp_ms\":1772592000000,\"app_user_id\":\"user_1\",\"product_id\":\"pro_monthly\",\"store\":\"APP_STORE\",\"price\":9.99,\"currency\":\"USD\",\"environment\":\"PRODUCTION\",\"subscriber_attributes\":{\"$email\":\"a:b,c@example.com\"}}}";

fn ts(value: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(value)
        .unwrap_or_else(|error| panic!("{value}: {error}"))
        .with_timezone(&Utc)
}

// ---- HTTP helpers ---------------------------------------------------------------------------

async fn call(
    router: &Router,
    path: &str,
    cookie: Option<&str>,
    authorization: Option<&str>,
) -> (StatusCode, Value) {
    let mut request = Request::builder().uri(path);
    if let Some(cookie) = cookie {
        request = request.header(http::header::COOKIE, cookie);
    }
    if let Some(authorization) = authorization {
        request = request.header(http::header::AUTHORIZATION, authorization);
    }
    let response = router
        .clone()
        .oneshot(request.body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
        .await
        .unwrap();
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).expect("JSON body")
    };
    (status, body)
}

const ADMIN: Option<&str> = Some("fr_session=sess_hooks_admin");

fn path(project: &str, route: &str) -> String {
    format!("/v2/projects/{project}/{route}")
}

/// The v2 error document, without `param`.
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

/// `GET …/webhooks/{webhook_id}/deliveries` ids, in order.
fn ids(body: &Value) -> Vec<&str> {
    body["items"]
        .as_array()
        .expect("items")
        .iter()
        .map(|item| item["id"].as_str().expect("id"))
        .collect()
}

// ---- The test -------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn webhook_reads_match_the_typescript() {
    let database = TestDatabase::start(SEED).await;
    let url = database.url();

    let client = connect_ready(&url).await;
    drop(client);

    let router = fr_api::router_with_state(AppState::with_clock(&url, ts(NOW)));

    // 1. The delivery switch states: creation order, and `limit`/`starting_after` are ignored (the
    //    TypeScript builds this list with `listOf(…, null)`).
    let (status, body) = call(&router, &path("proj_hooks", "webhooks"), ADMIN, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({
            "object": "list",
            "items": [
                {"object": "webhook_state", "id": "wh_alpha", "enabled": true},
                {"object": "webhook_state", "id": "wh_beta", "enabled": false},
                {"object": "webhook_state", "id": "wh_gamma", "enabled": true}
            ],
            "next_page": null,
            "url": "/v2/projects/proj_hooks/webhooks"
        })
    );
    let (status, page) = call(
        &router,
        &path("proj_hooks", "webhooks?limit=1&starting_after=wh_beta"),
        ADMIN,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{page}");
    assert_eq!(page, body, "limit and starting_after are ignored");
    // The states list never shows another project's hooks.
    let (status, body) = call(&router, &path("proj_other", "webhooks"), ADMIN, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");

    // 2. The webhook objects, paginated in creation order.
    let (status, body) = call(
        &router,
        &path("proj_hooks", "integrations/webhooks"),
        ADMIN,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({
            "object": "list",
            "items": [
                {
                    "object": "webhook_integration", "id": "wh_alpha", "project_id": "proj_hooks",
                    "name": "Alpha hook", "url": "https://example.com/hooks/alpha",
                    "environment": null, "event_types": [], "app_id": null,
                    "created_at": 1_769_904_000_000i64
                },
                {
                    "object": "webhook_integration", "id": "wh_beta", "project_id": "proj_hooks",
                    "name": "Beta hook", "url": "https://example.com/hooks/beta",
                    "environment": "sandbox",
                    "event_types": ["initial_purchase", "paywall_impression"], "app_id": null,
                    "created_at": 1_769_904_001_000i64
                },
                {
                    "object": "webhook_integration", "id": "wh_gamma", "project_id": "proj_hooks",
                    "name": "Gamma hook", "url": "https://example.com/hooks/gamma",
                    "environment": "production", "event_types": [], "app_id": null,
                    "created_at": 1_769_904_002_000i64
                }
            ],
            "next_page": null,
            "url": "/v2/projects/proj_hooks/integrations/webhooks"
        })
    );
    let (status, page) = call(
        &router,
        &path("proj_hooks", "integrations/webhooks?limit=2"),
        ADMIN,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{page}");
    assert_eq!(page["items"].as_array().unwrap().len(), 2);
    assert_eq!(
        page["next_page"],
        json!("/v2/projects/proj_hooks/integrations/webhooks?limit=2&starting_after=wh_beta")
    );
    let (status, page) = call(
        &router,
        &path(
            "proj_hooks",
            "integrations/webhooks?limit=2&starting_after=wh_beta",
        ),
        ADMIN,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{page}");
    assert_eq!(ids(&page), vec!["wh_gamma"]);
    assert_eq!(page["next_page"], json!(null));

    // 3. One webhook: the RevenueCat shape, no signing secret, and another project is a 404.
    let (status, body) = call(
        &router,
        &path("proj_hooks", "integrations/webhooks/wh_beta"),
        ADMIN,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({
            "object": "webhook_integration", "id": "wh_beta", "project_id": "proj_hooks",
            "name": "Beta hook", "url": "https://example.com/hooks/beta",
            "environment": "sandbox",
            "event_types": ["initial_purchase", "paywall_impression"], "app_id": null,
            "created_at": 1_769_904_001_000i64
        })
    );
    assert!(body.get("signing_secret").is_none(), "{body}");
    for id in ["wh_other", "wh_missing"] {
        let (status, body) = call(
            &router,
            &path("proj_hooks", &format!("integrations/webhooks/{id}")),
            ADMIN,
            None,
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{id}: {body}");
        assert_eq!(
            body,
            error_body(
                "resource_missing",
                "Webhook integration not found.",
                StatusCode::NOT_FOUND
            ),
            "{id}"
        );
    }

    // 4. The delivery log, newest first, every status mapped like `deliveryShape`.
    let (status, body) = call(
        &router,
        &path("proj_hooks", "webhooks/wh_alpha/deliveries"),
        ADMIN,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({
            "object": "list",
            "items": [
                {
                    "object": "webhook_delivery", "id": "dlv_06", "webhook_integration_id": "wh_alpha",
                    "event_id": "evt_06", "event_type": "CANCELLATION", "status": "delivered",
                    "attempts": 1, "next_attempt_at": null, "response_status": 200,
                    "response_ms": 42, "last_error": null, "created_at": 1_925_683_200_000i64
                },
                {
                    "object": "webhook_delivery", "id": "dlv_05", "webhook_integration_id": "wh_alpha",
                    "event_id": "evt_05", "event_type": "INITIAL_PURCHASE", "status": "held",
                    "attempts": 0, "next_attempt_at": null, "response_status": null,
                    "response_ms": null,
                    "last_error": "Held: the project owner has no plan. Start Pro to send it.",
                    "created_at": 1_925_683_200_000i64
                },
                {
                    "object": "webhook_delivery", "id": "dlv_04", "webhook_integration_id": "wh_alpha",
                    "event_id": "evt_04", "event_type": "TEST", "status": "pending",
                    "attempts": 2, "next_attempt_at": 1_927_670_401_000i64, "response_status": null,
                    "response_ms": null, "last_error": "connect ECONNREFUSED",
                    "created_at": 1_925_596_800_000i64
                },
                {
                    "object": "webhook_delivery", "id": "dlv_03", "webhook_integration_id": "wh_alpha",
                    "event_id": "evt_03", "event_type": "PAYWALL_IMPRESSION", "status": "pending",
                    "attempts": 1, "next_attempt_at": 1_927_670_400_000i64, "response_status": null,
                    "response_ms": null, "last_error": null, "created_at": 1_925_510_400_000i64
                },
                {
                    "object": "webhook_delivery", "id": "dlv_02", "webhook_integration_id": "wh_alpha",
                    "event_id": "evt_02", "event_type": "RENEWAL", "status": "failed",
                    "attempts": 6, "next_attempt_at": null, "response_status": 500,
                    "response_ms": 300, "last_error": "HTTP 500", "created_at": 1_925_424_000_000i64
                },
                {
                    "object": "webhook_delivery", "id": "dlv_01", "webhook_integration_id": "wh_alpha",
                    "event_id": "evt_01", "event_type": "INITIAL_PURCHASE", "status": "delivered",
                    "attempts": 1, "next_attempt_at": null, "response_status": 200,
                    "response_ms": 120, "last_error": null, "created_at": 1_925_337_600_000i64
                }
            ],
            "next_page": null,
            "url": "/v2/projects/proj_hooks/webhooks/wh_alpha/deliveries"
        })
    );

    // 5. Pagination: two per page, and the cursor is the last item of the previous page.
    let (status, page) = call(
        &router,
        &path("proj_hooks", "webhooks/wh_alpha/deliveries?limit=2"),
        ADMIN,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{page}");
    assert_eq!(ids(&page), vec!["dlv_06", "dlv_05"]);
    assert_eq!(
        page["next_page"],
        json!("/v2/projects/proj_hooks/webhooks/wh_alpha/deliveries?limit=2&starting_after=dlv_05")
    );
    let (status, page) = call(
        &router,
        &path(
            "proj_hooks",
            "webhooks/wh_alpha/deliveries?limit=2&starting_after=dlv_05",
        ),
        ADMIN,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{page}");
    assert_eq!(ids(&page), vec!["dlv_04", "dlv_03"]);
    // A cursor is a `(created_at, id)` position: dlv_06 and dlv_05 share a date, so asking after
    // dlv_06 must not repeat dlv_05.
    let (status, page) = call(
        &router,
        &path(
            "proj_hooks",
            "webhooks/wh_alpha/deliveries?starting_after=dlv_06",
        ),
        ADMIN,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{page}");
    assert_eq!(
        ids(&page),
        vec!["dlv_05", "dlv_04", "dlv_03", "dlv_02", "dlv_01"]
    );
    // `limit` clamps like `Number()`, and an unknown cursor is a 400.
    for (query, expected) in [
        ("limit=0", 1usize),
        ("limit=-3", 1),
        ("limit=2.9", 2),
        ("limit=abc", 6),
        ("limit=1000", 6),
    ] {
        let (status, page) = call(
            &router,
            &path(
                "proj_hooks",
                &format!("webhooks/wh_alpha/deliveries?{query}"),
            ),
            ADMIN,
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{query}: {page}");
        assert_eq!(page["items"].as_array().unwrap().len(), expected, "{query}");
    }
    let (status, body) = call(
        &router,
        &path(
            "proj_hooks",
            "webhooks/wh_alpha/deliveries?starting_after=nope",
        ),
        ADMIN,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        body,
        with_param(
            error_body(
                "parameter_error",
                "starting_after does not match a delivery of this webhook.",
                StatusCode::BAD_REQUEST
            ),
            "starting_after"
        )
    );
    // A delivery id of another webhook (same project) is not a member of this log.
    let (status, _) = call(
        &router,
        &path(
            "proj_hooks",
            "webhooks/wh_alpha/deliveries?starting_after=dlv_b1",
        ),
        ADMIN,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // 6. Status filters: `pending` also returns the delivery a job run is sending; an empty value
    //    is no filter; anything else is a 400 before the log is read.
    for (query, expected) in [
        ("status=pending", vec!["dlv_04", "dlv_03"]),
        ("status=delivered", vec!["dlv_06", "dlv_01"]),
        ("status=failed", vec!["dlv_02"]),
        ("status=held", vec!["dlv_05"]),
        (
            "status=",
            vec!["dlv_06", "dlv_05", "dlv_04", "dlv_03", "dlv_02", "dlv_01"],
        ),
    ] {
        let (status, page) = call(
            &router,
            &path(
                "proj_hooks",
                &format!("webhooks/wh_alpha/deliveries?{query}"),
            ),
            ADMIN,
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{query}: {page}");
        assert_eq!(ids(&page), expected, "{query}");
    }
    for query in ["status=sending", "status=Pending", "status=skipped"] {
        let (status, body) = call(
            &router,
            &path(
                "proj_hooks",
                &format!("webhooks/wh_alpha/deliveries?{query}"),
            ),
            ADMIN,
            None,
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{query}: {body}");
        assert_eq!(
            body,
            with_param(
                error_body(
                    "parameter_error",
                    "status must be pending, delivered, failed or held.",
                    StatusCode::BAD_REQUEST
                ),
                "status"
            ),
            "{query}"
        );
    }

    // 7. Paywall filters: `exclude`, `only`, and an empty value is an error (`!== undefined`).
    let (status, page) = call(
        &router,
        &path(
            "proj_hooks",
            "webhooks/wh_alpha/deliveries?paywall_events=exclude",
        ),
        ADMIN,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{page}");
    assert_eq!(
        ids(&page),
        vec!["dlv_06", "dlv_05", "dlv_04", "dlv_02", "dlv_01"]
    );
    let (status, page) = call(
        &router,
        &path(
            "proj_hooks",
            "webhooks/wh_alpha/deliveries?paywall_events=only&status=pending",
        ),
        ADMIN,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{page}");
    assert_eq!(ids(&page), vec!["dlv_03"]);
    for value in ["", "both"] {
        let (status, body) = call(
            &router,
            &path(
                "proj_hooks",
                &format!("webhooks/wh_alpha/deliveries?paywall_events={value}"),
            ),
            ADMIN,
            None,
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{value:?}: {body}");
        assert_eq!(
            body,
            with_param(
                error_body(
                    "parameter_error",
                    "paywall_events must be exclude or only.",
                    StatusCode::BAD_REQUEST
                ),
                "paywall_events"
            ),
            "{value:?}"
        );
    }

    // 8. A webhook without deliveries is an empty page; another project's webhook or a delivery of
    //    another webhook is a 404.
    let (status, body) = call(
        &router,
        &path("proj_hooks", "webhooks/wh_gamma/deliveries"),
        ADMIN,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({
            "object": "list", "items": [], "next_page": null,
            "url": "/v2/projects/proj_hooks/webhooks/wh_gamma/deliveries"
        })
    );
    for route in [
        "webhooks/wh_other/deliveries",
        "webhooks/wh_missing/deliveries",
        "webhooks/wh_other/deliveries/dlv_other",
        "webhooks/wh_alpha/deliveries/dlv_b1",
        "webhooks/wh_alpha/deliveries/nope",
    ] {
        let (status, body) = call(&router, &path("proj_hooks", route), ADMIN, None).await;
        let expected = if route.contains("webhooks/wh_alpha/deliveries/") {
            "Webhook delivery not found."
        } else {
            "Webhook integration not found."
        };
        assert_eq!(status, StatusCode::NOT_FOUND, "{route}: {body}");
        assert_eq!(
            body,
            error_body("resource_missing", expected, StatusCode::NOT_FOUND),
            "{route}"
        );
    }

    // 9. One delivery: what was sent (masked Authorization, the stored body), the cURL command,
    //    every attempt and the retention.
    let (status, body) = call(
        &router,
        &path("proj_hooks", "webhooks/wh_alpha/deliveries/dlv_02"),
        ADMIN,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    // The cURL command repeats the body verbatim.
    let expected_curl = format!(
        "curl -X POST 'https://example.com/hooks/alpha' \\\n  -H 'Content-Type: application/json' \\\n  -H 'User-Agent: FullRevenue-Webhooks/1.0' \\\n  -H 'Authorization: <your Authorization header value>' \\\n  -H 'X-RevenueCat-Webhook-Signature: t=1925424065,v1=cccc' \\\n  --data-binary @- <<'BODY'\n{DL_02_BODY}\nBODY"
    );
    assert_eq!(
        body,
        json!({
            "object": "webhook_delivery", "id": "dlv_02", "webhook_integration_id": "wh_alpha",
            "event_id": "evt_02", "event_type": "RENEWAL", "status": "failed", "attempts": 6,
            "next_attempt_at": null, "response_status": 500, "response_ms": 300,
            "last_error": "HTTP 500", "created_at": 1_925_424_000_000i64,
            "request": {
                "method": "POST",
                "url": "https://example.com/hooks/alpha",
                "headers": [
                    {"name": "Content-Type", "value": "application/json"},
                    {"name": "User-Agent", "value": "FullRevenue-Webhooks/1.0"},
                    {"name": "Authorization", "value": "Bearer ••••••••"},
                    {"name": "X-RevenueCat-Webhook-Signature", "value": "t=1925424065,v1=cccc"}
                ],
                "body": DL_02_BODY
            },
            "curl": expected_curl,
            "attempt_log": [
                {
                    "attempted_at": 1_925_424_005_000i64, "response_status": 500, "response_ms": 300,
                    "error": "HTTP 500", "response_body": "boom", "signature": "t=1925424005,v1=bbbb"
                },
                {
                    "attempted_at": 1_925_424_065_000i64, "response_status": 502, "response_ms": 310,
                    "error": "HTTP 502", "response_body": "upstream", "signature": "t=1925424065,v1=cccc"
                }
            ],
            "attempt_log_kept_days": 30
        })
    );

    // A sending delivery reads as pending and has no signature yet: the placeholder header and a
    // null attempt signature.
    let (status, body) = call(
        &router,
        &path("proj_hooks", "webhooks/wh_alpha/deliveries/dlv_04"),
        ADMIN,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["status"], json!("pending"));
    assert_eq!(body["next_attempt_at"], json!(1_927_670_401_000i64));
    assert_eq!(
        body["request"]["headers"][3]["value"],
        json!("t=<unix seconds>,v1=<HMAC-SHA256 of t.body>")
    );
    assert_eq!(body["attempt_log"][0]["signature"], json!(null));
    // The Beta hook's Authorization is masked, whatever its scheme.
    let (status, body) = call(
        &router,
        &path("proj_hooks", "webhooks/wh_beta/deliveries/dlv_b2"),
        ADMIN,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["request"]["headers"],
        json!([
            {"name": "Content-Type", "value": "application/json"},
            {"name": "User-Agent", "value": "FullRevenue-Webhooks/1.0"},
            {"name": "Authorization", "value": "Basic ••••••••"},
            {"name": "X-RevenueCat-Webhook-Signature", "value": "t=1925769605,v1=eeee"}
        ])
    );
    // No Authorization header on the wire when the webhook has none: the other project's admin
    // (an outsider here) reads its own hook's delivery.
    let (status, body) = call(
        &router,
        &path("proj_other", "webhooks/wh_other/deliveries/dlv_other"),
        Some("fr_session=sess_hooks_outsider"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["request"]["headers"],
        json!([
            {"name": "Content-Type", "value": "application/json"},
            {"name": "User-Agent", "value": "FullRevenue-Webhooks/1.0"},
            {"name": "X-RevenueCat-Webhook-Signature", "value": "t=1925856005,v1=ffff"}
        ])
    );
    assert!(!body["curl"].as_str().unwrap().contains("Authorization"));

    // 10. Auth: viewers read the logs but not the bodies; a member is refused; an outsider is a
    //     404; a missing or expired session is the 401.
    for cookie in [
        "fr_session=sess_hooks_admin",
        "fr_session=sess_hooks_viewer",
        "fr_session=sess_hooks_dev",
    ] {
        for route in [
            "webhooks",
            "integrations/webhooks",
            "webhooks/wh_alpha/deliveries",
        ] {
            let (status, body) =
                call(&router, &path("proj_hooks", route), Some(cookie), None).await;
            assert_eq!(status, StatusCode::OK, "{cookie} {route}: {body}");
        }
        let (status, body) = call(
            &router,
            &path("proj_hooks", "webhooks/wh_alpha/deliveries/dlv_02"),
            Some(cookie),
            None,
        )
        .await;
        let expected = if cookie.contains("viewer") {
            StatusCode::FORBIDDEN
        } else {
            StatusCode::OK
        };
        assert_eq!(status, expected, "{cookie}: {body}");
        if status == StatusCode::FORBIDDEN {
            assert_eq!(
                body,
                error_body(
                    "authorization_error",
                    "Your role in this project (viewer) does not allow this. Ask a project admin.",
                    StatusCode::FORBIDDEN
                )
            );
        }
    }
    let (status, body) = call(
        &router,
        &path("proj_hooks", "webhooks"),
        Some("fr_session=sess_hooks_member"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(
        body,
        error_body(
            "authorization_error",
            "Your role in this project (member) does not allow this. Ask a project admin.",
            StatusCode::FORBIDDEN
        )
    );
    for cookie in [
        "fr_session=sess_hooks_outsider",
        "fr_session=sess_hooks_expired",
        "fr_session=unknown",
        "",
    ] {
        let (status, body) = call(
            &router,
            &path("proj_hooks", "webhooks"),
            (!cookie.is_empty()).then_some(cookie),
            None,
        )
        .await;
        let expected =
            if cookie.is_empty() || cookie.contains("expired") || cookie.contains("unknown") {
                StatusCode::UNAUTHORIZED
            } else {
                StatusCode::NOT_FOUND
            };
        assert_eq!(status, expected, "{cookie}: {body}");
        if status == StatusCode::UNAUTHORIZED {
            assert_eq!(
                body["message"],
                json!("Missing API key. Send Authorization: Bearer <secret key>.")
            );
        } else {
            assert_eq!(body["message"], json!("Project not found."));
        }
    }

    // 11. Secret keys: each route needs its own scope; read_write also reads; another project's key
    //     is a 404, a public key a 403, an unknown key a 401.
    for route in [
        "webhooks",
        "integrations/webhooks",
        "integrations/webhooks/wh_alpha",
        "webhooks/wh_alpha/deliveries",
    ] {
        let (status, body) = call(
            &router,
            &path("proj_hooks", route),
            None,
            Some("Bearer sk_hooks_read"),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{route}: {body}");
    }
    let (status, body) = call(
        &router,
        &path("proj_hooks", "webhooks/wh_alpha/deliveries/dlv_02"),
        None,
        Some("Bearer sk_hooks_read"),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(
        body,
        error_body(
            "authorization_error",
            "This API key is missing the permission(s): project_configuration:integrations:read_write.",
            StatusCode::FORBIDDEN
        )
    );
    for route in [
        "webhooks",
        "integrations/webhooks",
        "webhooks/wh_alpha/deliveries",
        "webhooks/wh_alpha/deliveries/dlv_02",
    ] {
        let (status, body) = call(
            &router,
            &path("proj_hooks", route),
            None,
            Some("Bearer sk_hooks_write"),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{route}: {body}");
        let (status, body) = call(
            &router,
            &path("proj_hooks", route),
            None,
            Some("Bearer sk_hooks_all"),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{route}: {body}");
    }
    let (status, body) = call(
        &router,
        &path("proj_hooks", "webhooks"),
        None,
        Some("Bearer sk_hooks_none"),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(
        body,
        error_body(
            "authorization_error",
            "This API key is missing the permission(s): project_configuration:integrations:read.",
            StatusCode::FORBIDDEN
        )
    );
    let (status, body) = call(
        &router,
        &path("proj_hooks", "webhooks"),
        None,
        Some("Bearer sk_hooks_other"),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body["message"], json!("Project not found."));
    let (status, body) = call(
        &router,
        &path("proj_hooks", "webhooks"),
        None,
        Some("Bearer appl_hooks0123456789"),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(
        body["message"],
        json!(
            "API v2 requires a secret API key (sk_...). Public app keys only work with the SDK \
             endpoints."
        )
    );
    let (status, body) = call(
        &router,
        &path("proj_hooks", "webhooks"),
        None,
        Some("Bearer sk_unknown"),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    assert_eq!(body["message"], json!("Invalid API key."));
}
