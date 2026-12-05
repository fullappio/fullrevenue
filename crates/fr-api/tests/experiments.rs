#![recursion_limit = "512"]

//! The experiments API and its SDK overlay against a real database.
//!
//! It opens a temp SQLite file with the generated schema, seeds [`SEED`](experiments_seed.sql) and
//! calls the axum router with `tower::ServiceExt::oneshot`, with the clock fixed at
//! 2026-09-01T12:00:00Z.
//!
//! What it proves:
//! - the list (created order, `enrolled_customers`, pagination), one experiment and the 404s;
//! - create (201, defaults per type, `max(priority)+1`, `offering_a`/`offering_b`, variants by
//!   position), update (partial, inline rules vs saved audience, the live-edit lock), delete;
//! - the status transitions (start, resume, pause, stop, the refusals) and their timestamps;
//! - the 409 when the row changed between the read and the write (a trigger suppresses the update);
//! - the reorder transaction and its refusals;
//! - the estimate's seven-day window, audience filters, share and per-variant split;
//! - the full results document against a golden generated from the TypeScript route with the same
//!   clock (`experiments_results_golden.json`), the environment/paywall/platform/country filters,
//!   sandbox rows and the CSV exports byte for byte;
//! - every zod message the dashboard's bodies produce, with its `param`;
//! - auth: 401 without a session, 403 by role and by key scope (the estimate needs both scopes), 404
//!   for another project;
//! - the SDK overlay: a held enrolment (variant b: premium, `gate` → trial), a rule overlaid by the
//!   variant (the two cases the targeting differential used to diverge on), a paused experiment, a
//!   stopped one, a new enrolment recorded once with its `EXPERIMENT_ENROLLMENT` event, a sandbox
//!   enrolment, and the Play app's packages.

use axum::Router;
use axum::body::Body;
use chrono::{DateTime, Utc};
use http::{Request, StatusCode};
use serde_json::{Value, json};
use tower::ServiceExt;

use fr_api::AppState;

use fr_db::Executor;
use fr_test_support::{TestDb as TestDatabase, connect_ready};

/// The fixed request time: `2026-09-01T12:00:00.000Z`.
const NOW: &str = "2026-09-01T12:00:00Z";

const SEED: &str = include_str!("sqlite/experiments_seed.sql");

const RESULTS_GOLDEN: &str = include_str!("experiments_results_golden.json");

/// Suppresses every update of the `exp_race` row, so the row is unchanged between the read and the
/// write, exactly like a start or stop that landed meanwhile (the 409).
///
/// PostgreSQL: a `plpgsql` trigger that returns `NULL`. SQLite has no `plpgsql`; `RAISE(IGNORE)`
/// in a `BEFORE` trigger skips the row's update the same way.
const RACE_TRIGGER: &str = "create trigger fr_skip_exp_race before update on experiments \
     for each row when (old.id = 'exp_race') begin select raise(ignore); end";
const DROP_RACE_TRIGGER: &str = "drop trigger fr_skip_exp_race";

fn ts(value: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(value)
        .unwrap_or_else(|error| panic!("{value}: {error}"))
        .with_timezone(&Utc)
}

/// `new Date(value).getTime()`.
fn ms(value: &str) -> i64 {
    ts(value).timestamp_millis()
}

// ---- HTTP helpers ---------------------------------------------------------------------------

const ADMIN: Option<&str> = Some("fr_session=sess_admin");

fn path(route: &str) -> String {
    format!("/v2/projects/proj_exp/{route}")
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

async fn call_json(
    router: &Router,
    method: &str,
    path: &str,
    cookie: Option<&str>,
    authorization: Option<&str>,
    headers: &[(&str, &str)],
    body: Option<&Value>,
) -> (StatusCode, Value) {
    let mut request = Request::builder().method(method).uri(path);
    if let Some(cookie) = cookie {
        request = request.header(http::header::COOKIE, cookie);
    }
    if let Some(authorization) = authorization {
        request = request.header(http::header::AUTHORIZATION, authorization);
    }
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    if body.is_some() {
        request = request.header(http::header::CONTENT_TYPE, "application/json");
    }
    let body = body
        .map(|body| Body::from(body.to_string()))
        .unwrap_or_else(Body::empty);
    let response = router
        .clone()
        .oneshot(request.body(body).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 8 * 1024 * 1024)
        .await
        .unwrap()
        .to_vec();
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).expect("JSON body")
    };
    (status, body)
}

async fn call_text(
    router: &Router,
    path: &str,
    cookie: Option<&str>,
) -> (StatusCode, String, Option<String>) {
    let mut request = Request::builder().method("GET").uri(path);
    if let Some(cookie) = cookie {
        request = request.header(http::header::COOKIE, cookie);
    }
    let response = router
        .clone()
        .oneshot(request.body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let _content_type = response
        .headers()
        .get(http::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);
    let disposition = response
        .headers()
        .get(http::header::CONTENT_DISPOSITION)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);
    let bytes = axum::body::to_bytes(response.into_body(), 8 * 1024 * 1024)
        .await
        .unwrap()
        .to_vec();
    (
        status,
        String::from_utf8(bytes).expect("utf-8 CSV"),
        disposition,
    )
}

async fn get(router: &Router, path: &str, cookie: Option<&str>) -> (StatusCode, Value) {
    call_json(router, "GET", path, cookie, None, &[], None).await
}

async fn post(
    router: &Router,
    path: &str,
    cookie: Option<&str>,
    body: &Value,
) -> (StatusCode, Value) {
    call_json(router, "POST", path, cookie, None, &[], Some(body)).await
}

async fn delete(router: &Router, path: &str, cookie: Option<&str>) -> (StatusCode, Value) {
    call_json(router, "DELETE", path, cookie, None, &[], None).await
}

/// `GET /v1/offerings` (no subscriber) for one SDK key and headers.
async fn sdk_offerings(
    router: &Router,
    key: &str,
    headers: &[(&str, &str)],
) -> (StatusCode, Value) {
    call_json(
        router,
        "GET",
        "/v1/offerings",
        None,
        Some(&format!("Bearer {key}")),
        headers,
        None,
    )
    .await
}

/// `GET /v1/subscribers/{id}/offerings` for one SDK key and headers.
async fn subscriber_offerings(
    router: &Router,
    user: &str,
    key: &str,
    headers: &[(&str, &str)],
) -> (StatusCode, Value) {
    call_json(
        router,
        "GET",
        &format!("/v1/subscribers/{user}/offerings"),
        None,
        Some(&format!("Bearer {key}")),
        headers,
        None,
    )
    .await
}

// ---- Expected documents ---------------------------------------------------------------------

/// The English SDK words (`variableWords("en_US")`), the same table the offerings tests assert.
fn english_words() -> Value {
    json!({
        "annual": "annual", "annual_short": "yr", "annually": "annually", "daily": "daily",
        "day": "day", "day_short": "day", "free_price": "free", "month": "month",
        "month_short": "mo", "monthly": "monthly",
        "num_day_zero": "%d days", "num_day_one": "%d day", "num_day_two": "%d days",
        "num_day_few": "%d days", "num_day_many": "%d days", "num_day_other": "%d days",
        "num_month_zero": "%d months", "num_month_one": "%d month", "num_month_two": "%d months",
        "num_month_few": "%d months", "num_month_many": "%d months", "num_month_other": "%d months",
        "num_week_zero": "%d weeks", "num_week_one": "%d week", "num_week_two": "%d weeks",
        "num_week_few": "%d weeks", "num_week_many": "%d weeks", "num_week_other": "%d weeks",
        "num_year_zero": "%d years", "num_year_one": "%d year", "num_year_two": "%d years",
        "num_year_few": "%d years", "num_year_many": "%d years", "num_year_other": "%d years",
        "num_days_short": "%dd", "num_weeks_short": "%dwk", "num_months_short": "%dmo",
        "num_years_short": "%dyr", "percent": "%d%%", "week": "week", "week_short": "wk",
        "weekly": "weekly", "year": "year", "year_short": "yr", "yearly": "yearly",
    })
}

fn plain_ui_config() -> Value {
    json!({
        "app": { "colors": {}, "fonts": {} },
        "custom_variables": {},
        "localizations": { "en_US": english_words() },
        "variable_config": {
            "function_compatibility_map": {},
            "variable_compatibility_map": {},
        },
    })
}

fn offering(description: &str, identifier: &str, metadata: Value, packages: Value) -> Value {
    json!({
        "description": description,
        "identifier": identifier,
        "metadata": metadata,
        "has_paywall_components": false,
        "packages": packages,
    })
}

/// `offeringsJSON` for `proj_exp` and the iOS app: three live offerings, the archived one left out.
fn catalog_document() -> Value {
    json!({
        "current_offering_id": "default",
        "offerings": [
            offering("Standard", "default", Value::Null, json!([
                { "identifier": "$rc_monthly", "platform_product_identifier": "com.exp.monthly" },
            ])),
            offering("Premium", "premium", json!({ "tier": 2 }), json!([
                { "identifier": "$rc_annual", "platform_product_identifier": "com.exp.annual" },
            ])),
            offering("Trial", "trial", Value::Null, json!([
                { "identifier": "$rc_weekly", "platform_product_identifier": "com.exp.trial" },
            ])),
        ],
        "placements": { "fallback_offering_id": "default", "offering_ids_by_placement": {} },
        "ui_config": plain_ui_config(),
    })
}

/// `catalog_document()` with one targeting/experiment overlay.
fn served(current: &str, placements: Value, rule: Option<(&str, i64)>) -> Value {
    let mut body = catalog_document();
    body["current_offering_id"] = json!(current);
    body["placements"] =
        json!({ "fallback_offering_id": current, "offering_ids_by_placement": placements });
    if let Some((rule_id, revision)) = rule {
        body["targeting"] = json!({ "revision": revision, "rule_id": rule_id });
    }
    body
}

// ---- The test -------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn experiments_match_the_typescript() {
    let database = TestDatabase::start("").await;
    let url = database.url();

    let client = connect_ready(&url).await;
    client
        .batch_execute(SEED)
        .await
        .expect("seed the experiments fixture");
    // The 409: a trigger suppresses the update, so the row is unchanged between the read and the
    // write, exactly like a start or stop that landed meanwhile.
    client
        .batch_execute(RACE_TRIGGER)
        .await
        .expect("install the suppression trigger");
    drop(client);

    let router = fr_api::router_with_state(AppState::with_clock(&url, ts(NOW)));

    // 1. The list: created order, every field, `enrolled_customers`, pagination.
    let (status, body) = get(&router, &path("experiments"), ADMIN).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let items = body["items"].as_array().expect("items");
    assert_eq!(items.len(), 8, "{body}");
    assert_eq!(body["object"], json!("list"));
    assert_eq!(body["next_page"], Value::Null);
    assert_eq!(body["url"], json!("/v2/projects/proj_exp/experiments"));
    let ids: Vec<&str> = items
        .iter()
        .map(|item| item["id"].as_str().unwrap())
        .collect();
    assert_eq!(
        ids,
        vec![
            "exp_open",
            "exp_draft",
            "exp_paused",
            "exp_running",
            "exp_stopped",
            "exp_race",
            "exp_archived",
            "exp_results",
        ]
    );
    assert_eq!(
        items[3],
        json!({
            "object": "experiment",
            "id": "exp_running",
            "project_id": "proj_exp",
            "name": "Checkout copy",
            "type": "paywall_design",
            "status": "running",
            "primary_metric": "initial_conversion_rate",
            "secondary_metrics": ["conversion_to_paying", "realized_ltv_per_customer"],
            "notes": "## Hypothesis",
            "enrollment": "new_and_existing",
            "track_paywall_views": true,
            "audience_id": "audexpnone0001",
            "audience_rules": null,
            "enrollment_percent": 100,
            "priority": 1,
            "variants": [
                { "id": "a", "name": "Control", "offering_id": "ofr_exp_default", "placements": {} },
                { "id": "b", "name": "Treatment", "offering_id": "ofr_exp_premium", "placements": { "gate": "ofr_exp_trial" } },
            ],
            "started_at": ms("2026-01-10T00:00:00Z"),
            "paused_at": null,
            "stopped_at": null,
            "created_at": ms("2026-01-10T00:00:00Z"),
            "updated_at": null,
            "enrolled_customers": 2,
        })
    );
    assert_eq!(items[7]["id"], json!("exp_results"));
    assert_eq!(items[7]["enrolled_customers"], json!(6));
    assert_eq!(items[2]["status"], json!("paused"));
    assert_eq!(items[2]["paused_at"], json!(ms("2026-01-20T00:00:00Z")));
    assert_eq!(items[4]["status"], json!("stopped"));
    assert_eq!(items[4]["stopped_at"], json!(ms("2026-02-01T00:00:00Z")));
    // Pagination: limit and the cursor keep the request's other parameters.
    let (status, body) = get(&router, &path("experiments?limit=2"), ADMIN).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["items"].as_array().unwrap().len(), 2);
    assert_eq!(
        body["next_page"],
        json!("/v2/projects/proj_exp/experiments?limit=2&starting_after=exp_draft")
    );
    let (status, body) = get(
        &router,
        &path("experiments?limit=2&starting_after=exp_draft"),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["items"][0]["id"], json!("exp_paused"));
    let (status, body) = get(&router, &path("experiments?starting_after=nope"), ADMIN).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        body,
        with_param(
            error_body(
                "parameter_error",
                "starting_after does not match an object in this list.",
                StatusCode::BAD_REQUEST
            ),
            "starting_after"
        )
    );

    // 2. One experiment, and the 404s.
    let (status, body) = get(&router, &path("experiments/exp_results"), ADMIN).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["name"], json!("Results test"));
    assert_eq!(body["enrolled_customers"], json!(6));
    assert_eq!(body["audience_id"], json!("audexpnone0001"));
    for route in ["experiments/exp_missing", "experiments/exp_other"] {
        let (status, body) = get(&router, &path(route), ADMIN).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{route}: {body}");
        assert_eq!(
            body,
            error_body(
                "resource_missing",
                "Experiment not found.",
                StatusCode::NOT_FOUND
            )
        );
    }

    // 3. Every malformed create body: zod's first issue, its `param` and its message.
    let variants = json!([
        { "offering_id": "ofr_exp_default" },
        { "offering_id": "ofr_exp_premium" }
    ]);
    let string_kinds = "Expected 'introductory_offer' | 'free_trial_offer' | 'paywall_design' | \
                        'price_point' | 'subscription_duration' | 'subscription_ordering' | 'other'";
    for (body, param, message) in [
        (
            json!([]),
            None,
            "Expected object, received array".to_owned(),
        ),
        (json!({}), Some("name"), "name: Required".to_owned()),
        (
            json!({ "name": "x" }),
            Some("variants"),
            "Send variants (a control and 1 to 3 treatments), or offering_a and offering_b."
                .to_owned(),
        ),
        (
            json!({ "name": "", "variants": variants }),
            Some("name"),
            "name: String must contain at least 1 character(s)".to_owned(),
        ),
        (
            json!({ "name": "x", "variants": [{ "offering_id": "ofr_exp_default" }] }),
            Some("variants"),
            "variants: Array must contain at least 2 element(s)".to_owned(),
        ),
        (
            json!({ "name": "x", "variants": [
                { "offering_id": "ofr_exp_default" },
                { "offering_id": "ofr_exp_premium", "placements": { "gate": "" } },
            ] }),
            Some("variants.1.placements.gate"),
            "variants.1.placements.gate: String must contain at least 1 character(s)".to_owned(),
        ),
        (
            json!({ "name": "x", "variants": [
                { "offering_id": "ofr_exp_default" },
                { "offering_id": "ofr_exp_premium", "extra": 1 },
            ] }),
            Some("variants.1"),
            "variants.1: Unrecognized key(s) in object: 'extra'".to_owned(),
        ),
        (
            json!({ "name": "x", "variants": [
                { "offering_id": "ofr_exp_default" },
                { "offering_id": "ofr_exp_trial", "id": "c" },
            ] }),
            Some("variants.1.id"),
            "variants.1.id: variant 2 is \"b\" (control a, then b, c, d).".to_owned(),
        ),
        (
            json!({ "name": "x", "type": "pricing", "variants": variants }),
            Some("type"),
            format!("type: Invalid enum value. {string_kinds}, received 'pricing'"),
        ),
        (
            json!({ "name": "x", "track_paywall_views": "yes", "variants": variants }),
            Some("track_paywall_views"),
            "track_paywall_views: Expected boolean, received string".to_owned(),
        ),
        (
            json!({ "name": "x", "enrollment_percent": 0, "variants": variants }),
            Some("enrollment_percent"),
            "enrollment_percent: Number must be greater than or equal to 1".to_owned(),
        ),
        (
            json!({ "name": "x", "enrollment_percent": 1.5, "variants": variants }),
            Some("enrollment_percent"),
            "enrollment_percent: Expected integer, received float".to_owned(),
        ),
        (
            json!({ "name": "x", "secondary_metrics": ["nope"], "variants": variants }),
            Some("secondary_metrics.0"),
            format!(
                "secondary_metrics.0: Invalid enum value. Expected {}, received 'nope'",
                [
                    "initial_conversion_rate",
                    "initial_conversions",
                    "trials_started",
                    "trials_completed",
                    "trials_converted",
                    "trial_conversion_rate",
                    "paid_customers",
                    "conversion_to_paying",
                    "active_subscribers",
                    "churned_subscribers",
                    "refunded_customers",
                    "refund_rate",
                    "realized_ltv",
                    "realized_ltv_per_customer",
                    "realized_ltv_per_paying_customer",
                    "mrr",
                    "mrr_per_customer",
                    "mrr_per_paying_customer",
                ]
                .iter()
                .map(|metric| format!("'{metric}'"))
                .collect::<Vec<_>>()
                .join(" | ")
            ),
        ),
        (
            json!({ "name": "x", "extra": 1, "variants": variants }),
            None,
            "Unrecognized key(s) in object: 'extra'".to_owned(),
        ),
    ] {
        let (status, body) = post(&router, &path("experiments"), ADMIN, &body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        let expected = match param {
            Some(param) => with_param(
                error_body("parameter_error", &message, StatusCode::BAD_REQUEST),
                param,
            ),
            None => error_body("parameter_error", &message, StatusCode::BAD_REQUEST),
        };
        assert_eq!(body, expected, "{body}");
    }

    // 4. Reference checks: variants and offerings.
    for (body, param, message) in [
        (
            json!({ "name": "x", "variants": [
                { "offering_id": "ofr_exp_default" },
                { "offering_id": "ofr_missing" },
            ] }),
            "variants.1.offering_id",
            "variants.1.offering_id: no such offering in this project, or it is archived.",
        ),
        (
            json!({ "name": "x", "variants": [
                { "offering_id": "ofr_exp_default" },
                { "offering_id": "ofr_exp_legacy" },
            ] }),
            "variants.1.offering_id",
            "variants.1.offering_id: no such offering in this project, or it is archived.",
        ),
        (
            json!({ "name": "x", "variants": [
                { "offering_id": "ofr_exp_default" },
                { "offering_id": "ofr_exp_premium", "placements": { "gate": "ofr_other_default" } },
            ] }),
            "variants.1.placements.gate",
            "variants.1.placements.gate: no such offering in this project, or it is archived.",
        ),
        (
            json!({ "name": "x", "variants": [
                { "offering_id": "ofr_exp_default" },
                { "offering_id": "ofr_exp_premium", "placements": { "bad key": "ofr_exp_trial" } },
            ] }),
            "variants.1.placements",
            "variants.1.placements: \"bad key\" is not a placement id (letters, digits, dots, dashes or underscores, up to 100).",
        ),
        (
            json!({ "name": "x", "variants": [
                { "offering_id": "ofr_exp_default" },
                { "offering_id": "ofr_exp_default" },
            ] }),
            "variants.1",
            "variants.1: Treatment B serves the same offering and placements as Control. Change its offering or a placement.",
        ),
    ] {
        let (status, body) = post(&router, &path("experiments"), ADMIN, &body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(body["message"], json!(message));
        assert_eq!(body["param"], json!(param));
    }
    // Audience checks: a 400 for a missing one, 400 for both members, 400 for an unsupported field.
    for (body, param, message) in [
        (
            json!({ "name": "x", "audience_id": "aud_missing", "variants": variants }),
            "audience_id",
            "audience_id: no such audience in this project.",
        ),
        (
            json!({ "name": "x", "audience_id": "audexpus000001", "audience_rules": { "groups": [] }, "variants": variants }),
            "audience_rules",
            "Send a saved audience (audience_id) or conditions (audience_rules), not both.",
        ),
        (
            json!({ "name": "x", "variants": variants, "audience_rules": { "groups": [{ "conditions": [{ "field": "shoeSize", "operator": "is", "value": "42" }] }] } }),
            "audience_rules.groups.0.conditions.0.field",
            "audience_rules.groups.0.conditions.0.field: shoeSize is not supported by this server.",
        ),
        (
            json!({ "name": "x", "variants": variants, "audience_rules": { "groups": [{ "conditions": [{ "field": "country", "operator": "shouts", "value": "US" }] }] } }),
            "audience_rules.groups.0.conditions.0.operator",
            "audience_rules.groups.0.conditions.0.operator: unknown operator shouts.",
        ),
        (
            json!({ "name": "x", "variants": variants, "offering_a": "ofr_exp_default", "offering_b": "ofr_exp_premium" }),
            "variants",
            "Send variants, or offering_a and offering_b, not both.",
        ),
        (
            json!({ "name": "x", "offering_a": "ofr_exp_default" }),
            "variants",
            "Send variants (a control and 1 to 3 treatments), or offering_a and offering_b.",
        ),
    ] {
        let (status, body) = post(&router, &path("experiments"), ADMIN, &body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(body["message"], json!(message));
        assert_eq!(body["param"], json!(param));
    }

    // 5. Create with the type's defaults: 201, `max(priority)+1`, draft, the two default variant names.
    let (status, created) = post(
        &router,
        &path("experiments"),
        ADMIN,
        &json!({
            "name": "  New test  ",
            "variants": [
                { "offering_id": "ofr_exp_default" },
                { "offering_id": "ofr_exp_premium", "placements": { "gate": "ofr_exp_trial", "none": null } },
            ],
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let created_id = created["id"].as_str().expect("id").to_owned();
    assert!(created_id.starts_with("prexp"), "{created_id}");
    assert_eq!(created_id.len(), 15, "{created_id}");
    assert_eq!(
        created,
        json!({
            "object": "experiment",
            "id": created_id,
            "project_id": "proj_exp",
            "name": "New test",
            "type": "other",
            "status": "draft",
            "primary_metric": "initial_conversion_rate",
            "secondary_metrics": ["conversion_to_paying", "realized_ltv_per_customer"],
            "notes": "",
            "enrollment": "new",
            "track_paywall_views": false,
            "audience_id": null,
            "audience_rules": null,
            "enrollment_percent": 100,
            "priority": 8,
            "variants": [
                { "id": "a", "name": "Control", "offering_id": "ofr_exp_default", "placements": {} },
                { "id": "b", "name": "Treatment B", "offering_id": "ofr_exp_premium", "placements": { "gate": "ofr_exp_trial", "none": null } },
            ],
            "started_at": null,
            "paused_at": null,
            "stopped_at": null,
            "created_at": ms(NOW),
            "updated_at": null,
            "enrolled_customers": 0,
        })
    );
    // Every optional member, the `offering_a`/`offering_b` path and inline rules.
    let (status, full) = post(
        &router,
        &path("experiments"),
        ADMIN,
        &json!({
            "name": "Full test",
            "type": "price_point",
            "primary_metric": "realized_ltv_per_customer",
            "secondary_metrics": ["conversion_to_paying", "refund_rate"],
            "notes": "## Hypothesis",
            "enrollment": "new_and_existing",
            "audience_rules": { "groups": [{ "conditions": [{ "field": "country", "operator": "is", "value": "US" }] }] },
            "enrollment_percent": 25,
            "offering_a": "ofr_exp_default",
            "offering_b": "ofr_exp_premium",
            "variants": Value::Null,
        }),
    )
    .await;
    // `variants: null` is not the member: zod rejects it.
    assert_eq!(status, StatusCode::BAD_REQUEST, "{full}");
    assert_eq!(full["param"], json!("variants"));
    assert_eq!(
        full["message"],
        json!("variants: Expected array, received null")
    );
    let (status, full) = post(
        &router,
        &path("experiments"),
        ADMIN,
        &json!({
            "name": "Full test",
            "type": "price_point",
            "primary_metric": "realized_ltv_per_customer",
            "secondary_metrics": ["conversion_to_paying", "refund_rate"],
            "notes": "## Hypothesis",
            "enrollment": "new_and_existing",
            "audience_id": "audexpus000001",
            "enrollment_percent": 25,
            "offering_a": "ofr_exp_default",
            "offering_b": "ofr_exp_premium",
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{full}");
    let full_id = full["id"].as_str().expect("id").to_owned();
    assert_eq!(full["type"], json!("price_point"));
    assert_eq!(full["primary_metric"], json!("realized_ltv_per_customer"));
    assert_eq!(full["enrollment"], json!("new_and_existing"));
    assert_eq!(full["track_paywall_views"], json!(true));
    assert_eq!(full["audience_id"], json!("audexpus000001"));
    assert_eq!(full["enrollment_percent"], json!(25));
    assert_eq!(full["priority"], json!(9));
    assert_eq!(
        full["variants"],
        json!([
            { "id": "a", "name": "Control", "offering_id": "ofr_exp_default", "placements": {} },
            { "id": "b", "name": "Treatment B", "offering_id": "ofr_exp_premium", "placements": {} },
        ])
    );
    // The tracking refusal.
    let (status, body) = post(
        &router,
        &path("experiments"),
        ADMIN,
        &json!({
            "name": "x",
            "enrollment": "new_and_existing",
            "track_paywall_views": false,
            "variants": variants,
        }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["param"], json!("track_paywall_views"));

    // 6. Update a draft: only the members sent change; the audience members exclude each other.
    let (status, body) = post(
        &router,
        &path(&format!("experiments/{full_id}")),
        ADMIN,
        &json!({ "name": "Full test, renamed", "notes": null }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["param"], json!("notes"));
    let (status, body) = post(
        &router,
        &path(&format!("experiments/{full_id}")),
        ADMIN,
        &json!({
            "name": "Full test, renamed",
            "audience_rules": { "groups": [{ "conditions": [{ "field": "platform", "operator": "is", "value": "android" }] }] },
            "enrollment_percent": 40,
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["name"], json!("Full test, renamed"));
    assert_eq!(body["audience_id"], Value::Null);
    assert_eq!(
        body["audience_rules"],
        json!({ "groups": [{ "conditions": [{ "field": "platform", "operator": "is", "value": "android" }] }] })
    );
    assert_eq!(body["enrollment_percent"], json!(40));
    assert_eq!(body["updated_at"], json!(ms(NOW)));
    // Clearing the audience writes both members null.
    let (status, body) = post(
        &router,
        &path(&format!("experiments/{full_id}")),
        ADMIN,
        &json!({ "audience_id": null }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["audience_id"], Value::Null);
    assert_eq!(body["audience_rules"], Value::Null);
    // An empty update is valid and bumps `updated_at` only.
    let (status, body) = post(
        &router,
        &path(&format!("experiments/{full_id}")),
        ADMIN,
        &json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["name"], json!("Full test, renamed"));
    // A missing experiment is a 404 before the body is read.
    let (status, body) = post(
        &router,
        &path("experiments/exp_missing"),
        ADMIN,
        &json!({ "name": "" }),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    // The update bodies zod rejects.
    for (body, param, message) in [
        (
            json!({ "name": "" }),
            Some("name"),
            "name: String must contain at least 1 character(s)".to_owned(),
        ),
        (
            json!({ "type": "pricing" }),
            Some("type"),
            format!("type: Invalid enum value. {string_kinds}, received 'pricing'"),
        ),
        (
            json!({ "extra": 1 }),
            None,
            "Unrecognized key(s) in object: 'extra'".to_owned(),
        ),
        (
            json!({ "variants": [{ "offering_id": "ofr_exp_default" }] }),
            Some("variants"),
            "variants: Array must contain at least 2 element(s)".to_owned(),
        ),
    ] {
        let (status, body) = post(
            &router,
            &path(&format!("experiments/{full_id}")),
            ADMIN,
            &body,
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        let expected = match param {
            Some(param) => with_param(
                error_body("parameter_error", &message, StatusCode::BAD_REQUEST),
                param,
            ),
            None => error_body("parameter_error", &message, StatusCode::BAD_REQUEST),
        };
        assert_eq!(body, expected);
    }
    // A running experiment locks everything but the live-editable members.
    let (status, body) = post(
        &router,
        &path("experiments/exp_running"),
        ADMIN,
        &json!({
            "variants": [{ "offering_id": "ofr_exp_default" }, { "offering_id": "ofr_exp_premium" }],
            "enrollment": "new",
            "audience_id": "audexpus000001",
        }),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(
        body,
        with_param(
            error_body(
                "unprocessable_entity_error",
                "Variants, enrollment, paywall tracking and audience can only change while the experiment is a draft (enrollment, audience_id, variants).",
                StatusCode::UNPROCESSABLE_ENTITY
            ),
            "enrollment"
        )
    );
    // The allowed members change on a running experiment.
    let (status, body) = post(
        &router,
        &path("experiments/exp_running"),
        ADMIN,
        &json!({ "notes": "live note", "primary_metric": "conversion_to_paying" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["notes"], json!("live note"));
    assert_eq!(body["primary_metric"], json!("conversion_to_paying"));
    // Restore it for the results fixture's expectations.
    let (status, body) = post(
        &router,
        &path("experiments/exp_running"),
        ADMIN,
        &json!({ "notes": "## Hypothesis", "primary_metric": "initial_conversion_rate" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    // 7. The 409: the row is unchanged between the read and the write (trigger-suppressed update).
    let (status, body) = post(
        &router,
        &path("experiments/exp_race"),
        ADMIN,
        &json!({ "name": "Race lost" }),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(
        body,
        error_body(
            "resource_locked_error",
            "The experiment changed while this request ran. Reload it and try again.",
            StatusCode::CONFLICT
        )
    );
    let (status, body) = post(
        &router,
        &path("experiments/exp_race/actions/start"),
        ADMIN,
        &json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    // The suppression was only for the 409: later writes must land.
    let client = connect_ready(&url).await;
    client
        .batch_execute(DROP_RACE_TRIGGER)
        .await
        .expect("drop the suppression trigger");
    drop(client);

    // 8. Delete: running is refused, a draft answers `deleted_at`, then 404.
    let (status, body) = delete(&router, &path("experiments/exp_running"), ADMIN).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(
        body,
        error_body(
            "unprocessable_entity_error",
            "Stop the experiment before deleting it.",
            StatusCode::UNPROCESSABLE_ENTITY
        )
    );
    let (status, body) = delete(&router, &path(&format!("experiments/{created_id}")), ADMIN).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({ "object": "experiment", "id": created_id, "deleted_at": ms(NOW) })
    );
    let (status, body) = delete(&router, &path(&format!("experiments/{created_id}")), ADMIN).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");

    // 9. Transitions: start, resume, pause, stop, and the refusals.
    let (status, draft) = post(
        &router,
        &path("experiments"),
        ADMIN,
        &json!({ "name": "Transition test", "variants": variants }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{draft}");
    let draft_id = draft["id"].as_str().unwrap().to_owned();
    let (status, running) = post(
        &router,
        &path(&format!("experiments/{draft_id}/actions/start")),
        ADMIN,
        &json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{running}");
    assert_eq!(running["status"], json!("running"));
    assert_eq!(running["started_at"], json!(ms(NOW)));
    assert_eq!(running["paused_at"], Value::Null);
    let (status, body) = post(
        &router,
        &path(&format!("experiments/{draft_id}/actions/start")),
        ADMIN,
        &json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["message"], json!("A running experiment cannot start."));
    let (status, paused) = post(
        &router,
        &path(&format!("experiments/{draft_id}/actions/pause")),
        ADMIN,
        &json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{paused}");
    assert_eq!(paused["status"], json!("paused"));
    assert_eq!(paused["paused_at"], json!(ms(NOW)));
    let (status, resumed) = post(
        &router,
        &path(&format!("experiments/{draft_id}/actions/start")),
        ADMIN,
        &json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{resumed}");
    assert_eq!(resumed["status"], json!("running"));
    assert_eq!(resumed["paused_at"], Value::Null);
    assert_eq!(resumed["started_at"], json!(ms(NOW)));
    let (status, stopped) = post(
        &router,
        &path(&format!("experiments/{draft_id}/actions/stop")),
        ADMIN,
        &json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{stopped}");
    assert_eq!(stopped["status"], json!("stopped"));
    assert_eq!(stopped["stopped_at"], json!(ms(NOW)));
    let (status, body) = post(
        &router,
        &path(&format!("experiments/{draft_id}/actions/start")),
        ADMIN,
        &json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(
        body["message"],
        json!(
            "A stopped experiment cannot start. A stopped experiment cannot run again: duplicate it instead."
        )
    );
    for (route, message) in [
        (
            "experiments/exp_draft/actions/pause",
            "A draft experiment cannot pause.",
        ),
        (
            "experiments/exp_draft/actions/stop",
            "A draft experiment cannot stop.",
        ),
        (
            "experiments/exp_archived/actions/start",
            "An offering of this experiment was deleted or archived. Pick another offering in each variant first.",
        ),
    ] {
        let (status, body) = post(&router, &path(route), ADMIN, &json!({})).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{route}: {body}");
        assert_eq!(body["message"], json!(message));
    }

    // 10. Reorder: every open experiment once, stopped ones after, then the wrong bodies.
    // The transition test's experiment is stopped, like the fixture's `exp_stopped`; build the list
    // from the API to stay exact.
    let (status, listed) = get(&router, &path("experiments"), ADMIN).await;
    assert_eq!(status, StatusCode::OK);
    let mut open: Vec<String> = listed["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|item| item["status"] != json!("stopped"))
        .map(|item| item["id"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(open.len(), 8, "{listed}");
    for (body, param, message) in [
        (
            json!({}),
            Some("experiment_ids"),
            "experiment_ids: Required".to_owned(),
        ),
        (
            json!({ "experiment_ids": [] }),
            Some("experiment_ids"),
            "experiment_ids: Array must contain at least 1 element(s)".to_owned(),
        ),
        (
            json!({ "experiment_ids": [1] }),
            Some("experiment_ids.0"),
            "experiment_ids.0: Expected string, received number".to_owned(),
        ),
        (
            json!({ "experiment_ids": ["exp_open"] }),
            Some("experiment_ids"),
            "experiment_ids must list every draft, running and paused experiment of the project once.".to_owned(),
        ),
        (
            json!({ "experiment_ids": ["exp_open"], "extra": 1 }),
            None,
            "Unrecognized key(s) in object: 'extra'".to_owned(),
        ),
    ] {
        let (status, body) = post(&router, &path("experiments/actions/reorder"), ADMIN, &body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        let expected = match param {
            Some(param) => with_param(
                error_body("parameter_error", &message, StatusCode::BAD_REQUEST),
                param,
            ),
            None => error_body("parameter_error", &message, StatusCode::BAD_REQUEST),
        };
        assert_eq!(body, expected);
    }
    open.reverse();
    let (status, body) = post(
        &router,
        &path("experiments/actions/reorder"),
        ADMIN,
        &json!({ "experiment_ids": open }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["url"], json!("/v2/projects/proj_exp/experiments"));
    assert_eq!(body["next_page"], Value::Null);
    let positions: Vec<i64> = body["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["priority"].as_i64().unwrap())
        .collect();
    assert_eq!(positions, (1..=10).collect::<Vec<_>>());
    assert_eq!(body["items"][0]["id"], json!(open[0].as_str()));
    assert_eq!(body["items"][8]["id"], json!("exp_stopped"));
    assert_eq!(body["items"].as_array().unwrap().len(), 10);
    // Restore the seed order for the rest of the assertions.
    let mut restored = open.clone();
    restored.reverse();
    let (status, _) = post(
        &router,
        &path("experiments/actions/reorder"),
        ADMIN,
        &json!({ "experiment_ids": restored }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // 11. The estimate: the seven-day window, audiences, share, per-variant split.
    let estimate = path("experiments/actions/estimate");
    for (body, expected) in [
        (
            json!({}),
            json!({ "object": "experiment_estimate", "period_days": 7, "matching_customers": 12, "enrolled_customers": 12, "customers_per_variant": 6, "is_approximate": false }),
        ),
        (
            json!({ "audience_id": "audexpus000001", "enrollment_percent": 50 }),
            json!({ "object": "experiment_estimate", "period_days": 7, "matching_customers": 6, "enrolled_customers": 3, "customers_per_variant": 1, "is_approximate": false }),
        ),
        (
            json!({
                "audience_rules": { "groups": [{ "conditions": [{ "field": "country", "operator": "is", "value": "DE" }] }] },
                "enrollment_percent": 25,
                "variant_count": 3,
            }),
            json!({ "object": "experiment_estimate", "period_days": 7, "matching_customers": 6, "enrolled_customers": 2, "customers_per_variant": 0, "is_approximate": false }),
        ),
        (
            json!({ "enrollment": "new_and_existing" }),
            json!({ "object": "experiment_estimate", "period_days": 7, "matching_customers": 14, "enrolled_customers": 14, "customers_per_variant": 7, "is_approximate": false }),
        ),
    ] {
        let (status, answer) = post(&router, &estimate, ADMIN, &body).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(answer, expected, "{body}");
    }
    let estimate_errors: [(Value, Option<&str>, String); 7] = [
        (
            json!({ "audience_id": "aud_missing" }),
            Some("audience_id"),
            "audience_id: no such audience in this project.".to_owned(),
        ),
        (
            json!({ "audience_id": "audexpus000001", "audience_rules": { "groups": [] } }),
            Some("audience_rules"),
            "Send a saved audience (audience_id) or conditions (audience_rules), not both."
                .to_owned(),
        ),
        (
            json!({ "audience_id": 3 }),
            Some("audience_id"),
            "audience_id: Expected string, received number".to_owned(),
        ),
        (
            json!({ "variant_count": 5 }),
            Some("variant_count"),
            "variant_count: Number must be less than or equal to 4".to_owned(),
        ),
        (
            json!({ "variant_count": 1.5 }),
            Some("variant_count"),
            "variant_count: Expected integer, received float".to_owned(),
        ),
        (
            json!({ "enrollment": "all" }),
            Some("enrollment"),
            "enrollment: Invalid enum value. Expected 'new' | 'new_and_existing', received 'all'"
                .to_owned(),
        ),
        (
            json!({ "extra": 1 }),
            None,
            "Unrecognized key(s) in object: 'extra'".to_owned(),
        ),
    ];
    for (body, param, message) in estimate_errors {
        let (status, body) = post(&router, &estimate, ADMIN, &body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        let expected = match param {
            Some(param) => with_param(
                error_body("parameter_error", &message, StatusCode::BAD_REQUEST),
                param,
            ),
            None => error_body("parameter_error", &message, StatusCode::BAD_REQUEST),
        };
        assert_eq!(body, expected);
    }

    // 12. Results: the full document against the TypeScript route's golden at the same clock.
    let golden: Value = serde_json::from_str(RESULTS_GOLDEN).expect("golden JSON");
    let results = path("experiments/exp_results/results");
    let (status, document) = get(&router, &format!("{results}?paywall=all"), ADMIN).await;
    assert_eq!(status, StatusCode::OK, "{document}");
    assert_eq!(document, golden["production_all"], "production results");
    let (status, document) = get(
        &router,
        &format!("{results}?environment=sandbox&paywall=all"),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{document}");
    assert_eq!(document, golden["sandbox_all"], "sandbox results");
    // Filters: the stored platform and country, case-insensitively; the options stay whole.
    let (status, document) = get(
        &router,
        &format!("{results}?platform=ios&paywall=all"),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(document["filters"]["platform"], json!("ios"));
    assert_eq!(document["filters"]["country"], Value::Null);
    assert_eq!(document["variants"]["items"][0]["customers"], json!(2));
    assert_eq!(document["variants"]["items"][1]["customers"], json!(0));
    assert_eq!(
        document["filter_options"],
        json!({ "platforms": ["android", "iOS"], "countries": ["DE", "US"] })
    );
    let (status, document) =
        get(&router, &format!("{results}?country=us&paywall=all"), ADMIN).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(document["variants"]["items"][0]["customers"], json!(2));
    assert_eq!(document["variants"]["items"][1]["customers"], json!(0));
    // The paywall filters: viewed and not viewed split the production enrolments.
    let (status, document) = get(&router, &format!("{results}?paywall=viewed"), ADMIN).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(document["filters"]["paywall"], json!("viewed"));
    assert_eq!(
        document["variants"]["items"][0]["paywall_viewers"],
        json!(0)
    );
    assert_eq!(
        document["variants"]["items"][1]["paywall_viewers"],
        json!(2)
    );
    assert_eq!(document["variants"]["items"][0]["customers"], json!(0));
    let (status, document) = get(&router, &format!("{results}?paywall=not_viewed"), ADMIN).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(document["variants"]["items"][0]["customers"], json!(2));
    assert_eq!(document["variants"]["items"][1]["customers"], json!(0));
    // A draft has no enrolments and no series.
    let (status, document) = get(&router, &path("experiments/exp_draft/results"), ADMIN).await;
    assert_eq!(status, StatusCode::OK, "{document}");
    assert_eq!(document["variants"]["items"][0]["customers"], json!(0));
    assert_eq!(document["series"]["days"], json!([]));
    // The filters' error bodies.
    for (query, param, message) in [
        (
            "environment=nope",
            "environment",
            "environment must be production or sandbox.",
        ),
        (
            "paywall=nope",
            "paywall",
            "paywall must be all, viewed or not_viewed.",
        ),
        ("kind=nope", "kind", "kind must be summary or daily."),
    ] {
        let route = if param == "kind" {
            format!("{results}/export?{query}")
        } else {
            format!("{results}?{query}")
        };
        let (status, body) = get(&router, &route, ADMIN).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{route}: {body}");
        assert_eq!(body["param"], json!(param));
        assert_eq!(body["message"], json!(message));
    }

    // 13. The CSV exports, byte for byte (the `csv.ts` layout).
    let (status, summary, disposition) = call_text(
        &router,
        &format!("{results}/export?kind=summary&paywall=all"),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        disposition.as_deref(),
        Some("attachment; filename=\"experiment-exp_results-summary-production-2026-09-01.csv\"")
    );
    assert_eq!(
        summary.lines().next().unwrap(),
        "variant_id,variant_name,offering_id,customers,metric,metric_name,value,numerator,denominator,lower_95,upper_95,lift,lift_lower_95,lift_upper_95,chance_to_beat_control"
    );
    assert!(summary.contains("a,Control,ofr_exp_default,2,initial_conversion_rate,Initial conversion rate,1,2,2,0.34238,1,,,,"), "{summary}");
    assert!(
        summary.contains("b,Treatment,ofr_exp_premium,2,realized_ltv,Realized LTV,9.98,,,,,,,,"),
        "{summary}"
    );
    assert!(summary.ends_with("\r\n"));
    assert!(summary.matches("\r\n").count() > 30);
    let (status, daily, _) = call_text(
        &router,
        &format!("{results}/export?kind=daily&environment=sandbox&paywall=all"),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        daily.lines().next().unwrap(),
        "date,variant_id,variant_name,initial_conversion_rate,initial_conversions,trials_started,trials_completed,trials_converted,trial_conversion_rate,paid_customers,conversion_to_paying,active_subscribers,churned_subscribers,refunded_customers,refund_rate,realized_ltv,realized_ltv_per_customer,realized_ltv_per_paying_customer,mrr,mrr_per_customer,mrr_per_paying_customer"
    );
    assert!(daily.contains("2026-08-25,a,Control,"), "{daily}");
    assert_eq!(daily.matches("\r\n").count(), 1 + 8 * 2);
    let (status, body) = get(&router, &format!("{results}/export?kind=nope"), ADMIN).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

    // 14. Auth: sessions by role, keys by scope, the estimate's two scopes, another project.
    let (status, body) = get(&router, &path("experiments"), None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(
        body,
        error_body(
            "authentication_error",
            "Missing API key. Send Authorization: Bearer <secret key>.",
            StatusCode::UNAUTHORIZED
        )
    );
    let (status, _) = get(
        &router,
        &path("experiments"),
        Some("fr_session=sess_viewer"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, body) = post(
        &router,
        &path("experiments/exp_draft/actions/start"),
        Some("fr_session=sess_viewer"),
        &json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(
        body,
        error_body(
            "authorization_error",
            "Your role in this project (viewer) does not allow this. Ask a project admin.",
            StatusCode::FORBIDDEN
        )
    );
    let (status, body) = get(
        &router,
        &path("experiments"),
        Some("fr_session=sess_member"),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    let (status, body) = get(
        &router,
        &path("experiments"),
        Some("fr_session=sess_outsider"),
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
    let (status, _) = call_json(
        &router,
        "GET",
        &path("experiments"),
        None,
        Some("Bearer sk_exp_read"),
        &[],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, body) = call_json(
        &router,
        "POST",
        &path("experiments/exp_draft"),
        None,
        Some("Bearer sk_exp_read"),
        &[],
        Some(&json!({ "name": "x" })),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(
        body,
        error_body(
            "authorization_error",
            "This API key is missing the permission(s): project_configuration:offerings:read_write.",
            StatusCode::FORBIDDEN
        )
    );
    let (status, body) = call_json(
        &router,
        "POST",
        &path("experiments/actions/estimate"),
        None,
        Some("Bearer sk_exp_read"),
        &[],
        Some(&json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(
        body,
        error_body(
            "authorization_error",
            "This API key is missing the permission(s): audiences:audiences:read.",
            StatusCode::FORBIDDEN
        )
    );
    let (status, body) = call_json(
        &router,
        "GET",
        &path("experiments"),
        None,
        Some("Bearer sk_exp_none"),
        &[],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(
        body,
        error_body(
            "authorization_error",
            "This API key is missing the permission(s): project_configuration:offerings:read.",
            StatusCode::FORBIDDEN
        )
    );
    let (status, body) = call_json(
        &router,
        "GET",
        &path("experiments"),
        None,
        Some("Bearer sk_unknown"),
        &[],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(
        body,
        error_body(
            "authentication_error",
            "Invalid API key.",
            StatusCode::UNAUTHORIZED
        )
    );

    // 15. The SDK overlay: the exact cases the targeting differential used to diverge on.
    // `user_exp`: held enrollment variant b, no rule: premium, `gate` → trial, no `targeting`.
    let (status, body) = subscriber_offerings(&router, "user_exp", "appl_exp_ios012345", &[]).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, served("premium", json!({ "gate": "trial" }), None));
    // `user_exp_rule`: the US rule then the variant's placements overlaid; `targeting` kept.
    let (status, body) =
        subscriber_offerings(&router, "user_exp_rule", "appl_exp_ios012345", &[]).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        served(
            "premium",
            json!({ "gate": "trial", "rule_gate": "premium" }),
            Some(("trgtexp0000001", 3)),
        )
    );
    // Paused: enrolled customers keep their variant; nobody new joins.
    let (status, body) =
        subscriber_offerings(&router, "user_paused", "appl_exp_ios012345", &[]).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["current_offering_id"], json!("premium"));
    assert_eq!(
        body["placements"],
        json!({ "fallback_offering_id": "premium", "offering_ids_by_placement": { "gate": "trial" } })
    );
    // Stopped: the enrollment is ignored, the project's current offering is served.
    let (status, body) =
        subscriber_offerings(&router, "user_stopped", "appl_exp_ios012345", &[]).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, catalog_document());
    // Not admitted (first seen before the running experiments started): the default offering.
    let (status, body) =
        subscriber_offerings(&router, "user_plain", "appl_exp_ios012345", &[]).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, catalog_document());
    // No customer: no experiment applies.
    let (status, body) = sdk_offerings(&router, "appl_exp_ios012345", &[]).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, catalog_document());
    // A new customer is enrolled once: variant b, `gate` → trial, and the enrollment event.
    let (status, body) =
        subscriber_offerings(&router, "user_admitted", "appl_exp_ios012345", &[]).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, served("premium", json!({ "gate": "trial" }), None));
    let (status, body) =
        subscriber_offerings(&router, "user_admitted", "appl_exp_ios012345", &[]).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["current_offering_id"], json!("premium"));
    // The sandbox header (and a Test Store key) enrolls in the sandbox environment.
    for (user, key, headers) in [
        (
            "user_sandbox",
            "appl_exp_ios012345",
            &[("x-is-sandbox", "true")][..],
        ),
        ("user_sandbox", "test_exp_ios012345", &[][..]),
    ] {
        let (status, body) = subscriber_offerings(&router, user, key, headers).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["current_offering_id"], json!("premium"));
    }
    // The Play app's packages, with the same experiment answer.
    let (status, body) = subscriber_offerings(&router, "user_exp", "goog_exp_play01234", &[]).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["current_offering_id"], json!("premium"));
    assert_eq!(
        body["offerings"][0]["packages"],
        json!([{ "identifier": "$rc_monthly", "platform_product_identifier": "play_monthly" }])
    );
    assert_eq!(body["offerings"][2]["packages"], json!([]));

    // 16. The enrollment rows and the event.
    let client = connect_ready(&url).await;
    let rows = client
        .query(
            "select customer_id, variant, is_sandbox from experiment_enrollments \
             where experiment_id = 'exp_open' order by customer_id",
            &[],
        )
        .await
        .expect("enrollments");
    let enrolled: Vec<(String, String, bool)> = rows
        .iter()
        .map(|row| {
            (
                row.get("customer_id"),
                row.get("variant"),
                row.get("is_sandbox"),
            )
        })
        .collect();
    assert_eq!(
        enrolled,
        vec![
            ("cus_exp_admitted".to_owned(), "b".to_owned(), false),
            ("cus_exp_sandbox".to_owned(), "b".to_owned(), true),
        ]
    );
    let rows = client
        .query(
            "select customer_id, environment, payload from events \
             where type = 'EXPERIMENT_ENROLLMENT' order by customer_id",
            &[],
        )
        .await
        .expect("events");
    assert_eq!(rows.len(), 2, "one event per new enrollment");
    let event = rows[0].get::<_, Value>("payload");
    assert_eq!(rows[0].get::<_, String>("customer_id"), "cus_exp_admitted");
    assert_eq!(rows[0].get::<_, String>("environment"), "production");
    assert_eq!(
        event,
        json!({
            "api_version": "1.0",
            "event": {
                "event_timestamp_ms": ms(NOW),
                "app_user_id": "user_admitted",
                "aliases": ["user_admitted"],
                "original_app_user_id": "user_admitted",
                "experiment_id": "exp_open",
                "experiment_variant": "b",
                "offering_id": "premium",
                "experiment_enrolled_at_ms": ms(NOW),
                "type": "EXPERIMENT_ENROLLMENT",
                "id": event["event"]["id"],
            }
        })
    );
    let id = event["event"]["id"].as_str().expect("uuid");
    assert_eq!(id.len(), 36);
    assert_eq!(id, id.to_uppercase());
    assert_eq!(rows[1].get::<_, String>("customer_id"), "cus_exp_sandbox");
    assert_eq!(rows[1].get::<_, String>("environment"), "sandbox");
    drop(client);
}
