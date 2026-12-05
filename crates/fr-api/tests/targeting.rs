#![recursion_limit = "512"]

//! Targeting rules and their effect on the SDK offerings against a real database.
//!
//! It opens a temp SQLite file with the generated schema, seeds [`SEED`](targeting_seed.sql) and
//! calls the axum router with `tower::ServiceExt::oneshot`, exactly like the Worker adapter will.
//!
//! What it proves:
//! - the rule list (position order, `ruleShape`, no pagination) and one rule;
//! - create (201, `max(position)+1`, `inactive`/`{}`/`revision 1` defaults), every optional member,
//!   update (partial, nullable clears, `revision + 1`), delete and reorder (atomic positions);
//! - the zod errors the dashboard's bodies produce, with their `param`/`message`;
//! - reference checks: another project's audience is a 404, another project's offering a 400
//!   `offering_id`/`placements.<name>`; an empty placement value is skipped like `if (o)`;
//! - auth: 401 without a session, 403 by role and by key scope, 404 for another project;
//! - `GET /v1/offerings` and `GET /v1/subscribers/{id}/offerings`: no match keeps the project's
//!   current offering and omits `targeting`; a match overlays the current offering and the
//!   placements; placements pointing at an archived offering are dropped and their rule still
//!   reports `targeting`; an offering override wins over targeting; SDK headers fill `platform`,
//!   `storefront` (alpha-3 normalised), `sdkVersion` and the rest; a rule with no audience applies to
//!   a request without a customer.
//!
//! The experiment overlay is applied by `fr_db::experiments`: `user_exp`, enrolled in a running
//! experiment, gets the variant's offering and placements after the rule (tests in
//! `experiments.rs` cover it; this file keeps the rule half).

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

const SEED: &str = include_str!("sqlite/targeting_seed.sql");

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
    format!("/v2/projects/proj_trgt/{route}")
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

/// The English SDK words (`variableWords("en_US")`), the same table `offerings.rs` asserts.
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

/// The `ui_config` of a project without brand colors or fonts.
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

/// `offeringsJSON` for `proj_trgt` and the iOS app: four active offerings, the archived one left
/// out, packages in position order.
fn catalog_document() -> Value {
    json!({
        "current_offering_id": "default",
        "offerings": [
            offering("Standard", "default", Value::Null, json!([
                { "identifier": "$rc_monthly", "platform_product_identifier": "com.app.monthly" },
            ])),
            offering("Premium", "premium", json!({ "tier": 2 }), json!([
                { "identifier": "$rc_annual", "platform_product_identifier": "com.app.annual" },
            ])),
            offering("Trial", "trial", Value::Null, json!([
                { "identifier": "$rc_weekly", "platform_product_identifier": "com.app.trial" },
            ])),
            offering("Alternate", "alternate", Value::Null, json!([])),
        ],
        "placements": { "fallback_offering_id": "default", "offering_ids_by_placement": {} },
        "ui_config": plain_ui_config(),
    })
}

/// `catalog_document()` with the targeting overlay of one answer.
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
async fn targeting_rules_match_the_typescript() {
    let database = TestDatabase::start("").await;
    let url = database.url();

    let client = connect_ready(&url).await;
    client
        .batch_execute(SEED)
        .await
        .expect("seed the targeting fixture");
    drop(client);

    let router = fr_api::router_with_state(AppState::with_clock(&url, ts(NOW)));

    // 1. The list: position order, every field, no pagination.
    let (status, body) = get(&router, &path("targeting_rules"), ADMIN).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let items = body["items"].as_array().expect("items");
    assert_eq!(items.len(), 9, "{body}");
    assert_eq!(body["object"], json!("list"));
    assert_eq!(body["next_page"], Value::Null);
    assert_eq!(body["url"], json!("/v2/projects/proj_trgt/targeting_rules"));
    assert_eq!(
        items[0],
        json!({
            "object": "targeting_rule",
            "id": "trgtandroid001",
            "project_id": "proj_trgt",
            "name": "Android first",
            "audience_id": "audtrgtand0001",
            "offering_id": "ofr_trgt_premium",
            "placements": { "onboarding_end": "ofr_trgt_trial", "no_paywall": null },
            "position": 0,
            "state": "active",
            "starts_at": Value::Null,
            "ends_at": Value::Null,
            "revision": 1,
            "created_at": ms("2026-01-09T00:00:00Z"),
        })
    );
    // The revision the SDK reports is this column.
    assert_eq!(items[1]["id"], json!("trgtus00000001"));
    assert_eq!(items[1]["revision"], json!(3));
    assert_eq!(
        items[1]["placements"],
        json!({
            "gate": "ofr_trgt_premium",
            "legacy_gate": "ofr_trgt_legacy",
            "ghost": "ofr_ghost",
            "number": 3,
        })
    );
    // The out-of-window rules keep their dates, in epoch milliseconds.
    assert_eq!(items[4]["ends_at"], json!(ms("2026-08-01T00:00:00Z")));
    assert_eq!(items[5]["starts_at"], json!(ms("2026-12-15T00:00:00Z")));
    assert_eq!(items[6]["state"], json!("inactive"));
    let positions: Vec<i64> = items
        .iter()
        .map(|item| item["position"].as_i64().unwrap())
        .collect();
    assert_eq!(positions, (0..9).collect::<Vec<_>>());

    // 2. One rule, and the 404s.
    let (status, body) = get(&router, &path("targeting_rules/trgtus00000001"), ADMIN).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["name"], json!("US first"));
    assert_eq!(body["audience_id"], json!("audtrgtus00001"));
    assert_eq!(body["created_at"], json!(ms("2026-01-09T00:00:01Z")));
    for (route, message) in [
        ("targeting_rules/trgt_missing", "Targeting rule not found."),
        (
            "targeting_rules/trgtother00001",
            "Targeting rule not found.",
        ),
    ] {
        let (status, body) = get(&router, &path(route), ADMIN).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{route}: {body}");
        assert_eq!(
            body,
            error_body("resource_missing", message, StatusCode::NOT_FOUND)
        );
    }

    // 3. Every malformed body: zod's first issue, its `param` and its message.
    for (body, param, message) in [
        (
            json!([]),
            None,
            "Expected object, received array".to_owned(),
        ),
        (json!({}), Some("name"), "name: Required".to_owned()),
        (
            json!({ "name": "x" }),
            Some("offering_id"),
            "offering_id: Required".to_owned(),
        ),
        (
            json!({ "name": "", "offering_id": "ofr_trgt_default" }),
            Some("name"),
            "name: String must contain at least 1 character(s)".to_owned(),
        ),
        (
            json!({ "name": "x", "offering_id": "", "audience_id": 3 }),
            Some("audience_id"),
            "audience_id: Expected string, received number".to_owned(),
        ),
        (
            json!({ "name": "x", "offering_id": "ofr_trgt_default", "state": "paused" }),
            Some("state"),
            "state: Invalid enum value. Expected 'active' | 'inactive', received 'paused'"
                .to_owned(),
        ),
        (
            json!({ "name": "x", "offering_id": "ofr_trgt_default", "state": null }),
            Some("state"),
            "state: Expected 'active' | 'inactive', received null".to_owned(),
        ),
        (
            json!({ "name": "x", "offering_id": "ofr_trgt_default", "starts_at": 1.5 }),
            Some("starts_at"),
            "starts_at: Expected integer, received float".to_owned(),
        ),
        (
            json!({ "name": "x", "offering_id": "ofr_trgt_default", "ends_at": "1" }),
            Some("ends_at"),
            "ends_at: Expected number, received string".to_owned(),
        ),
        (
            json!({ "name": "x", "offering_id": "ofr_trgt_default", "placements": [] }),
            Some("placements"),
            "placements: Expected object, received array".to_owned(),
        ),
        (
            json!({ "name": "x", "offering_id": "ofr_trgt_default", "placements": { "gate": 3 } }),
            Some("placements.gate"),
            "placements.gate: Expected string, received number".to_owned(),
        ),
        (
            json!({ "name": "x", "offering_id": "ofr_trgt_default", "placements": { "": "ofr_trgt_trial" } }),
            Some("placements."),
            "placements.: String must contain at least 1 character(s)".to_owned(),
        ),
        (
            json!({ "name": "x", "offering_id": "ofr_trgt_default", "extra": 1 }),
            None,
            "Unrecognized key(s) in object: 'extra'".to_owned(),
        ),
    ] {
        let (status, body) = post(&router, &path("targeting_rules"), ADMIN, &body).await;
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

    // A name over 256 UTF-16 units.
    let long_name = "a".repeat(257);
    let (status, body) = post(
        &router,
        &path("targeting_rules"),
        ADMIN,
        &json!({ "name": long_name, "offering_id": "ofr_trgt_default" }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        body["message"],
        json!("name: String must contain at most 256 character(s)")
    );

    // 4. Reference checks: 404 for an audience, 400 with the member's name for an offering.
    let (status, body) = post(
        &router,
        &path("targeting_rules"),
        ADMIN,
        &json!({ "name": "x", "offering_id": "ofr_trgt_default", "audience_id": "audother0000001" }),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(
        body,
        error_body(
            "resource_missing",
            "Audience not found.",
            StatusCode::NOT_FOUND
        )
    );
    for (body, param) in [
        (
            json!({ "name": "x", "offering_id": "ofr_other_default" }),
            "offering_id",
        ),
        (
            json!({ "name": "x", "offering_id": "ofr_trgt_default", "placements": { "gate": "ofr_other_default" } }),
            "placements.gate",
        ),
    ] {
        let (status, body) = post(&router, &path("targeting_rules"), ADMIN, &body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(
            body,
            with_param(
                error_body(
                    "parameter_error",
                    &format!("{param}: no such offering in this project."),
                    StatusCode::BAD_REQUEST
                ),
                param
            )
        );
    }

    // 5. Create with the defaults: 201, `max(position)+1`, inactive, no placement, revision 1.
    let (status, created) = post(
        &router,
        &path("targeting_rules"),
        ADMIN,
        &json!({ "name": "Everyone else", "offering_id": "ofr_trgt_premium" }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let created_id = created["id"].as_str().expect("id").to_owned();
    assert!(created_id.starts_with("trgt"), "{created_id}");
    assert_eq!(created_id.len(), 16, "{created_id}");
    assert_eq!(
        created,
        json!({
            "object": "targeting_rule",
            "id": created_id,
            "project_id": "proj_trgt",
            "name": "Everyone else",
            "audience_id": Value::Null,
            "offering_id": "ofr_trgt_premium",
            "placements": {},
            "position": 9,
            "state": "inactive",
            "starts_at": Value::Null,
            "ends_at": Value::Null,
            "revision": 1,
            "created_at": ms(NOW),
        })
    );

    // Every optional member, an empty placement value included.
    let (status, full) = post(
        &router,
        &path("targeting_rules"),
        ADMIN,
        &json!({
            "name": "Full rule",
            "audience_id": "audtrgtus00001",
            "offering_id": "ofr_trgt_trial",
            "placements": { "gate": "ofr_trgt_premium", "none": null, "empty": "" },
            "state": "active",
            "starts_at": ms("2026-09-01T00:00:00Z"),
            "ends_at": ms("2026-10-01T00:00:00Z"),
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{full}");
    let full_id = full["id"].as_str().expect("id").to_owned();
    assert_eq!(full["position"], json!(10));
    assert_eq!(full["state"], json!("active"));
    assert_eq!(full["starts_at"], json!(ms("2026-09-01T00:00:00Z")));
    assert_eq!(
        full["placements"],
        json!({ "gate": "ofr_trgt_premium", "none": null, "empty": "" })
    );
    let (status, body) = get(&router, &path(&format!("targeting_rules/{full_id}")), ADMIN).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, full);

    // 6. Update: only the members sent change, `revision` always bumps.
    let (status, body) = post(
        &router,
        &path(&format!("targeting_rules/{full_id}")),
        ADMIN,
        &json!({ "name": "Full rule, renamed" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["name"], json!("Full rule, renamed"));
    assert_eq!(body["revision"], json!(2));
    assert_eq!(body["offering_id"], json!("ofr_trgt_trial"));
    assert_eq!(body["starts_at"], json!(ms("2026-09-01T00:00:00Z")));
    // Clearing the nullable members writes null; the placements object is replaced whole.
    let (status, body) = post(
        &router,
        &path(&format!("targeting_rules/{full_id}")),
        ADMIN,
        &json!({ "audience_id": null, "starts_at": null, "ends_at": null, "placements": {} }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["audience_id"], Value::Null);
    assert_eq!(body["starts_at"], Value::Null);
    assert_eq!(body["ends_at"], Value::Null);
    assert_eq!(body["placements"], json!({}));
    assert_eq!(body["revision"], json!(3));
    // An empty body still bumps the revision, like the TypeScript's `.set({ ..., revision: +1 })`.
    let (status, body) = post(
        &router,
        &path(&format!("targeting_rules/{id}", id = full_id)),
        ADMIN,
        &json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["revision"], json!(4));
    // A rule of another project is a 404 before the body is read.
    let (status, body) = post(
        &router,
        &path("targeting_rules/trgtother00001"),
        ADMIN,
        &json!({ "name": "" }),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(
        body,
        error_body(
            "resource_missing",
            "Targeting rule not found.",
            StatusCode::NOT_FOUND
        )
    );
    // Bad update bodies.
    for (body, param, message) in [
        (
            json!({ "name": "" }),
            "name",
            "name: String must contain at least 1 character(s)".to_owned(),
        ),
        (
            json!({ "state": "paused" }),
            "state",
            "state: Invalid enum value. Expected 'active' | 'inactive', received 'paused'"
                .to_owned(),
        ),
        (
            json!({ "extra": 1 }),
            "",
            "Unrecognized key(s) in object: 'extra'".to_owned(),
        ),
    ] {
        let (status, body) = post(
            &router,
            &path(&format!("targeting_rules/{full_id}")),
            ADMIN,
            &body,
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        let expected = if param.is_empty() {
            error_body("parameter_error", &message, StatusCode::BAD_REQUEST)
        } else {
            with_param(
                error_body("parameter_error", &message, StatusCode::BAD_REQUEST),
                param,
            )
        };
        assert_eq!(body, expected);
    }
    // An update naming another project's offering is the same 400.
    let (status, body) = post(
        &router,
        &path(&format!("targeting_rules/{full_id}")),
        ADMIN,
        &json!({ "offering_id": "ofr_other_default" }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["param"], json!("offering_id"));

    // 7. Delete: 200 with the request time, then 404; the other created rule too.
    for id in [&created_id, &full_id] {
        let (status, body) = delete(&router, &path(&format!("targeting_rules/{id}")), ADMIN).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(
            body,
            json!({ "object": "targeting_rule", "id": id, "deleted_at": ms(NOW) })
        );
        let (status, body) = delete(&router, &path(&format!("targeting_rules/{id}")), ADMIN).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    }

    // 8. The SDK offerings, with and without a matching rule.
    //
    // No customer and no header: no rule matches, the project's current offering and no
    // `targeting` field.
    let (status, body) = sdk_offerings(&router, "appl_trgt_ios012345", &[]).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, catalog_document());
    // A customer no rule matches (`user_plain`): the same document.
    let (status, body) =
        subscriber_offerings(&router, "user_plain", "appl_trgt_ios012345", &[]).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, catalog_document());
    // The stored platform ("android", lower-cased) matches "Android first": premium, the placement
    // overlay, a null placement kept, and the rule's revision.
    let (status, body) = subscriber_offerings(&router, "user_de", "appl_trgt_ios012345", &[]).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        served(
            "premium",
            json!({ "onboarding_end": "trial", "no_paywall": null }),
            Some(("trgtandroid001", 1)),
        )
    );
    // A US customer: the trial offering, "gate" → premium, and "legacy_gate", "ghost" and "number"
    // dropped ("the archived offering and ids the answer does not list).
    let (status, body) = subscriber_offerings(&router, "user_us", "appl_trgt_ios012345", &[]).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        served(
            "trial",
            json!({ "gate": "premium" }),
            Some(("trgtus00000001", 3)),
        )
    );
    assert_eq!(
        body["offerings"][2]["packages"],
        json!([
            { "identifier": "$rc_weekly", "platform_product_identifier": "com.app.trial" },
        ])
    );
    // No customer, `X-Platform: android`: the header fills the context, so the rule applies.
    let (status, body) =
        sdk_offerings(&router, "appl_trgt_ios012345", &[("x-platform", "android")]).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        served(
            "premium",
            json!({ "onboarding_end": "trial", "no_paywall": null }),
            Some(("trgtandroid001", 1)),
        )
    );
    // A French customer with an alpha-3 storefront header: the stored country wins over the header
    // (`country` stays FR), and the storefront condition normalises "USA" to "US" and matches.
    let (status, body) = subscriber_offerings(
        &router,
        "user_fr",
        "appl_trgt_ios012345",
        &[("x-storefront", "USA")],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        served(
            "premium",
            json!({ "store_gate": "trial" }),
            Some(("trgtstore00001", 1)),
        )
    );
    // The same customer with an Android header: the platform rule comes first.
    let (status, body) = subscriber_offerings(
        &router,
        "user_fr",
        "appl_trgt_ios012345",
        &[("x-platform", "Android")],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["current_offering_id"], json!("premium"));
    assert_eq!(
        body["targeting"],
        json!({ "revision": 1, "rule_id": "trgtandroid001" })
    );
    // The stored `sdkVersion` matches "SDK 4.9+"; the alternate offering has no package.
    let (status, body) =
        subscriber_offerings(&router, "user_sdk", "appl_trgt_ios012345", &[]).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        served("alternate", json!({}), Some(("trgtsdk0000001", 1)))
    );
    assert_eq!(body["offerings"][3]["packages"], json!([]));
    // The header wins over a stored SDK version: `user_plain` has none.
    let (status, body) = subscriber_offerings(
        &router,
        "user_plain",
        "appl_trgt_ios012345",
        &[("x-version", "5.1.0")],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["current_offering_id"], json!("alternate"));
    assert_eq!(
        body["targeting"],
        json!({ "revision": 1, "rule_id": "trgtsdk0000001" })
    );
    // A custom attribute decides the VIP rule.
    let (status, body) =
        subscriber_offerings(&router, "user_vip", "appl_trgt_ios012345", &[]).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        served(
            "alternate",
            json!({ "vip_gate": "premium" }),
            Some(("trgtvip0000001", 1)),
        )
    );
    // The rule's offering is archived: nothing to serve, so the current offering stays the
    // project's, but the rule is still reported.
    let (status, body) =
        subscriber_offerings(&router, "user_legacy", "appl_trgt_ios012345", &[]).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        served("default", json!({}), Some(("trgtlegacy0001", 1)))
    );
    // An offering override wins over targeting: premium, the project's current fallback, no
    // `targeting` (the TypeScript returns before `resolveOfferings`).
    let (status, body) =
        subscriber_offerings(&router, "user_override", "appl_trgt_ios012345", &[]).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let mut expected = catalog_document();
    expected["current_offering_id"] = json!("premium");
    assert_eq!(body, expected);
    // A first-launch customer is created by the request and matched by its headers.
    let (status, body) = subscriber_offerings(
        &router,
        "user_new",
        "appl_trgt_ios012345",
        &[("x-platform", "android")],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["current_offering_id"], json!("premium"));
    assert_eq!(
        body["targeting"],
        json!({ "revision": 1, "rule_id": "trgtandroid001" })
    );
    let (status, body) = subscriber_offerings(
        &router,
        "user_new",
        "appl_trgt_ios012345",
        &[("x-platform", "android")],
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body["targeting"],
        json!({ "revision": 1, "rule_id": "trgtandroid001" })
    );
    // The Play app's packages come from its own product, and targeting is app-independent.
    let (status, body) = subscriber_offerings(&router, "user_us", "goog_trgt_play01234", &[]).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["current_offering_id"], json!("trial"));
    assert_eq!(
        body["offerings"][0]["packages"],
        json!([{ "identifier": "$rc_monthly", "platform_product_identifier": "play_monthly" }])
    );
    assert_eq!(body["offerings"][2]["packages"], json!([]));
    // Another project's only rule has no audience: it applies to a request without a customer.
    let (status, body) = sdk_offerings(&router, "appl_trgt_open01234", &[]).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["current_offering_id"], json!("open_rule"));
    assert_eq!(
        body["placements"],
        json!({ "fallback_offering_id": "open_rule", "offering_ids_by_placement": { "gate": "open_default" } })
    );
    assert_eq!(
        body["targeting"],
        json!({ "revision": 2, "rule_id": "trgtopen000001" })
    );
    // The experiment a customer is enrolled in overlays the rule: premium, `gate` → trial, and no
    // `targeting` field (`user_exp` matches no rule).
    let (status, body) =
        subscriber_offerings(&router, "user_exp", "appl_trgt_ios012345", &[]).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, served("premium", json!({ "gate": "trial" }), None));
    let (status, body) =
        subscriber_offerings(&router, "user_exp_rule", "appl_trgt_ios012345", &[]).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        served(
            "premium",
            json!({ "gate": "trial" }),
            Some(("trgtus00000001", 3)),
        )
    );

    // 9. A rule written through the API decides the SDK answer, and deactivating it restores the
    //    default: the same rows, read by the same handler.
    let (status, body) = post(
        &router,
        &path("targeting_rules"),
        ADMIN,
        &json!({
            "name": "Everyone on premium",
            "offering_id": "ofr_trgt_premium",
            "placements": { "gate": "ofr_trgt_trial" },
            "state": "active",
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let everyone_id = body["id"].as_str().unwrap().to_owned();
    assert_eq!(body["position"], json!(9));
    let (status, body) =
        subscriber_offerings(&router, "user_plain", "appl_trgt_ios012345", &[]).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let mut expected = catalog_document();
    expected["current_offering_id"] = json!("premium");
    expected["placements"] = json!({
        "fallback_offering_id": "premium",
        "offering_ids_by_placement": { "gate": "trial" },
    });
    expected["targeting"] = json!({ "revision": 1, "rule_id": everyone_id });
    assert_eq!(body, expected);
    let (status, body) = post(
        &router,
        &path(&format!("targeting_rules/{everyone_id}")),
        ADMIN,
        &json!({ "state": "inactive" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["revision"], json!(2));
    let (status, body) =
        subscriber_offerings(&router, "user_plain", "appl_trgt_ios012345", &[]).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, catalog_document());
    let (status, body) = delete(
        &router,
        &path(&format!("targeting_rules/{everyone_id}")),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    // 10. Reorder: every rule once, positions rewritten; then the wrong bodies.
    let ids: Vec<String> = get(&router, &path("targeting_rules"), ADMIN).await.1["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["id"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(ids.len(), 9);
    for (body, message) in [
        (json!({}), ("rule_ids", "rule_ids: Required".to_owned())),
        (
            json!({ "rule_ids": [] }),
            (
                "rule_ids",
                "rule_ids: Array must contain at least 1 element(s)".to_owned(),
            ),
        ),
        (
            json!({ "rule_ids": [1] }),
            (
                "rule_ids.0",
                "rule_ids.0: Expected string, received number".to_owned(),
            ),
        ),
        (
            json!({ "rule_ids": ["trgtandroid001"], "extra": true }),
            ("", "Unrecognized key(s) in object: 'extra'".to_owned()),
        ),
        (
            json!({ "rule_ids": ["trgtandroid001"] }),
            (
                "rule_ids",
                "rule_ids must list every targeting rule of the project once.".to_owned(),
            ),
        ),
        (
            json!({ "rule_ids": [ids[0], ids[1], ids[2], ids[3], ids[4], ids[5], ids[6], ids[7], ids[8], ids[0]] }),
            (
                "rule_ids",
                "rule_ids must list every targeting rule of the project once.".to_owned(),
            ),
        ),
    ] {
        let (status, body) = post(
            &router,
            &path("targeting_rules/actions/reorder"),
            ADMIN,
            &body,
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        let (param, message) = message;
        let expected = if param.is_empty() {
            error_body("parameter_error", &message, StatusCode::BAD_REQUEST)
        } else {
            with_param(
                error_body("parameter_error", &message, StatusCode::BAD_REQUEST),
                param,
            )
        };
        assert_eq!(body, expected, "{body}");
    }
    let mut reversed = ids.clone();
    reversed.reverse();
    let (status, body) = post(
        &router,
        &path("targeting_rules/actions/reorder"),
        ADMIN,
        &json!({ "rule_ids": reversed }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["url"], json!("/v2/projects/proj_trgt/targeting_rules"));
    assert_eq!(body["next_page"], Value::Null);
    let listed: Vec<&str> = body["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["id"].as_str().unwrap())
        .collect();
    assert_eq!(
        listed,
        reversed.iter().map(String::as_str).collect::<Vec<_>>()
    );
    let positions: Vec<i64> = body["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["position"].as_i64().unwrap())
        .collect();
    assert_eq!(positions, (0..9).collect::<Vec<_>>());

    // 11. Auth and the project check.
    let (status, body) = get(&router, &path("targeting_rules"), None).await;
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
        &path("targeting_rules"),
        Some("fr_session=sess_viewer"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, body) = post(
        &router,
        &path("targeting_rules"),
        Some("fr_session=sess_viewer"),
        &json!({ "name": "x", "offering_id": "ofr_trgt_default" }),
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
        &path("targeting_rules"),
        Some("fr_session=sess_member"),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    let (status, body) = get(
        &router,
        &path("targeting_rules"),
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
    let (status, body) = call_json(
        &router,
        "GET",
        &path("targeting_rules"),
        None,
        Some("Bearer sk_targeting_read"),
        &[],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = call_json(
        &router,
        "POST",
        &path("targeting_rules"),
        None,
        Some("Bearer sk_targeting_read"),
        &[],
        Some(&json!({ "name": "x", "offering_id": "ofr_trgt_default" })),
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
        "GET",
        &path("targeting_rules"),
        None,
        Some("Bearer sk_targeting_none"),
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
        &path("targeting_rules"),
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
}
