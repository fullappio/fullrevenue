//! The charts v2 routes against a real database:
//! `GET /v2/projects/{id}/charts/{chart}` and `.../options`, the customers drill-down (JSON and
//! CSV), saved charts and chart annotations.
//!
//! It opens a temp SQLite file with the generated schema, seeds one project with a fixed clock
//! (`2026-09-01T12:00:00Z`, `crates/fr-api/tests/sqlite/charts_seed.sql`) and calls the axum router
//! with `tower::ServiceExt::oneshot`.
//!
//! What it proves:
//! - full-document goldens (`charts_golden.json`) for Revenue by day/week/month, segments (store,
//!   product), a country filter, an aggregate-only answer, MRR, New Customers, Churn, Trials, a
//!   cohort table and the options endpoint;
//! - the customers drill-down: Json sample with statuses and the CSV with its headers and row;
//! - `realtime=false`: the daily rollups answer a request from a fresh generation, with the same
//!   document as the live computation and `x-fullrevenue-chart-source: rollups`;
//! - saved charts and annotations CRUD, their list envelopes and validation errors;
//! - auth: session cookie roles, secret keys (read, read_write, missing scope, another project),
//!   the missing-key 401 and the non-member 404.

use std::path::{Path, PathBuf};

use axum::Router;
use axum::body::Body;
use chrono::{DateTime, Utc};
use http::{HeaderMap, Method, Request, StatusCode};
use serde_json::{Value, json};
use tower::ServiceExt;

use fr_api::AppState;

use fr_db::Executor;
use fr_db::connect;
use fr_test_support::{TestDb as TestDatabase, connect_ready};

const CHARTS_SEED: &str = include_str!("sqlite/charts_seed.sql");

const NOW: &str = "2026-09-01T12:00:00Z";
const PROJECT: &str = "proj_charts_diff";
const ADMIN: &str = "fr_session=sess_ch_admin";

fn ts(value: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(value)
        .unwrap_or_else(|error| panic!("{value}: {error}"))
        .with_timezone(&Utc)
}

async fn setup() -> (TestDatabase, AppState, Router) {
    let database = TestDatabase::start(CHARTS_SEED).await;
    drop(connect_ready(&database.url()).await);
    let state = AppState::with_clock(database.url(), ts(NOW));
    let app = fr_api::router_with_state(state.clone());
    (database, state, app)
}

struct Answer {
    status: StatusCode,
    headers: HeaderMap,
    body: Vec<u8>,
}

impl Answer {
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or_else(|error| {
            panic!(
                "not JSON ({}): {error}: {}",
                self.status,
                String::from_utf8_lossy(&self.body)
            )
        })
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
}

async fn call(
    app: &Router,
    method: Method,
    path: &str,
    cookie: &str,
    body: Option<Value>,
) -> Answer {
    let mut request = Request::builder()
        .method(method)
        .uri(path)
        .header("accept", "application/json");
    if !cookie.is_empty() {
        request = request.header("cookie", cookie);
    }
    let body = match body {
        Some(value) => {
            request = request.header("content-type", "application/json");
            Body::from(value.to_string())
        }
        None => Body::empty(),
    };
    let response = app
        .clone()
        .oneshot(request.body(body).expect("request"))
        .await
        .expect("response");
    let status = response.status();
    let headers = response.headers().clone();
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body")
        .to_vec();
    Answer {
        status,
        headers,
        body,
    }
}

async fn get(app: &Router, path: &str) -> Answer {
    call(app, Method::GET, path, ADMIN, None).await
}

fn golden_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/charts_golden.json")
}

/// Path -> key of the documents compared against `charts_golden.json`. The golden holds full
/// documents; every field is compared.
const GOLDEN_REQUESTS: &[(&str, &str)] = &[
    (
        "revenue_day",
        "/v2/projects/proj_charts_diff/charts/revenue?start_date=2026-08-01&end_date=2026-08-31&resolution=day",
    ),
    (
        "revenue_week",
        "/v2/projects/proj_charts_diff/charts/revenue?start_date=2026-08-01&end_date=2026-08-31&resolution=week",
    ),
    (
        "revenue_month_segment_store",
        "/v2/projects/proj_charts_diff/charts/revenue?start_date=2026-06-01&end_date=2026-08-31&resolution=month&segment=store",
    ),
    (
        "revenue_segment_product_filter_country",
        "/v2/projects/proj_charts_diff/charts/revenue?start_date=2026-08-01&end_date=2026-08-31&resolution=week&segment=product&filters=%5B%7B%22name%22%3A%22country%22%2C%22values%22%3A%5B%22US%22%5D%7D%5D",
    ),
    (
        "revenue_aggregate_total",
        "/v2/projects/proj_charts_diff/charts/revenue?start_date=2026-08-01&end_date=2026-08-31&resolution=week&aggregate=total",
    ),
    (
        "mrr_month",
        "/v2/projects/proj_charts_diff/charts/mrr?start_date=2026-06-01&end_date=2026-08-31&resolution=month",
    ),
    (
        "customers_new_week",
        "/v2/projects/proj_charts_diff/charts/customers_new?start_date=2026-08-01&end_date=2026-08-31&resolution=week",
    ),
    (
        "churn_month",
        "/v2/projects/proj_charts_diff/charts/churn?start_date=2026-06-01&end_date=2026-08-31&resolution=month",
    ),
    (
        "trials_month",
        "/v2/projects/proj_charts_diff/charts/trials?start_date=2026-06-01&end_date=2026-08-31&resolution=month",
    ),
    (
        "cohort_table",
        "/v2/projects/proj_charts_diff/charts/cohort_explorer?start_date=2026-06-01&end_date=2026-08-31&resolution=month",
    ),
    (
        "revenue_options",
        "/v2/projects/proj_charts_diff/charts/revenue/options",
    ),
    (
        "customer_center_options",
        "/v2/projects/proj_charts_diff/charts/customer_center_survey_responses/options",
    ),
    (
        "customers_json",
        "/v2/projects/proj_charts_diff/charts/revenue/customers?start_date=2026-08-01&end_date=2026-08-31&limit=5",
    ),
    (
        "customers_segment_json",
        "/v2/projects/proj_charts_diff/charts/revenue/customers?start_date=2026-08-01&end_date=2026-08-31&segment=store",
    ),
];

fn diff(left: &Value, right: &Value, path: &str, out: &mut Vec<String>) {
    if out.len() >= 20 {
        return;
    }
    if let (Value::Object(a), Value::Object(b)) = (left, right) {
        let mut keys: Vec<&String> = a.keys().chain(b.keys()).collect();
        keys.sort();
        keys.dedup();
        for key in keys {
            let next = if path.is_empty() {
                format!("/{key}")
            } else {
                format!("{path}/{key}")
            };
            match (a.get(key), b.get(key)) {
                (Some(x), Some(y)) => diff(x, y, &next, out),
                (Some(x), None) => out.push(format!("{next}: only in actual: {x}")),
                (None, Some(y)) => out.push(format!("{next}: only in golden: {y}")),
                (None, None) => {}
            }
        }
        return;
    }
    if let (Value::Array(a), Value::Array(b)) = (left, right) {
        if a.len() != b.len() {
            out.push(format!("{path}: length {} != {}", a.len(), b.len()));
            return;
        }
        for (index, (x, y)) in a.iter().zip(b.iter()).enumerate() {
            diff(x, y, &format!("{path}/{index}"), out);
        }
        return;
    }
    if left != right {
        out.push(format!("{path}: {left} != {right}"));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn charts_routes() {
    let (_database, state, app) = setup().await;
    let update = std::env::var("FR_CHARTS_UPDATE_GOLDEN").as_deref() == Ok("1");
    let mut golden: serde_json::Map<String, Value> = if update {
        serde_json::Map::new()
    } else {
        serde_json::from_str(&std::fs::read_to_string(golden_path()).expect("charts_golden.json"))
            .expect("golden JSON")
    };
    let mut failures: Vec<String> = Vec::new();
    for (key, path) in GOLDEN_REQUESTS {
        let answer = get(&app, path).await;
        assert_eq!(answer.status, StatusCode::OK, "{path}: {}", answer.text());
        let body = answer.json();
        if update {
            golden.insert((*key).to_owned(), body);
        } else {
            let expected = golden
                .get(*key)
                .unwrap_or_else(|| panic!("no golden {key}"));
            diff(&body, expected, "", &mut failures);
        }
    }
    if update {
        std::fs::write(
            golden_path(),
            format!(
                "{}\n",
                serde_json::to_string_pretty(&Value::Object(golden)).expect("pretty")
            ),
        )
        .expect("write golden");
    } else {
        assert!(
            failures.is_empty(),
            "golden differences:\n{}",
            failures.join("\n")
        );
    }

    // CSV: same data as the JSON sample, every contributor (100 at most here), fixed file name.
    let csv = get(
        &app,
        "/v2/projects/proj_charts_diff/charts/revenue/customers?start_date=2026-08-01&end_date=2026-08-31&format=csv",
    )
    .await;
    assert_eq!(csv.status, StatusCode::OK);
    assert_eq!(
        csv.headers.get("content-type").unwrap(),
        "text/csv; charset=utf-8"
    );
    assert_eq!(
        csv.headers.get("content-disposition").unwrap(),
        "attachment; filename=\"revenue-customers-2026-09-01.csv\""
    );
    assert_eq!(csv.headers.get("x-fullrevenue-total-count").unwrap(), "6");
    let text = csv.text();
    assert!(text.starts_with(
        "App User ID,Customer ID,Status,Store,Product,Latest purchase,First seen,Revenue (USD)\r\n"
    ));
    assert!(text.contains("ana,cus_ch_ana,Active,app_store,charts_pro_monthly,2026-08-27T10:00:00.000Z,2026-06-01T00:00:00.000Z,16.511\r\n"));
    assert!(text.ends_with("\r\n"));

    // `realtime=false`: once a fresh generation exists, the rollups answer and the document is the
    // same as the live computation at the same clock.
    let live = get(
        &app,
        "/v2/projects/proj_charts_diff/charts/revenue?start_date=2026-08-01&end_date=2026-08-31",
    )
    .await;
    assert_eq!(
        live.headers.get("x-fullrevenue-chart-source").unwrap(),
        "live"
    );
    let input = fr_db::charts::load(
        &connect(&_database.url()).await.expect("connect"),
        &fr_db::charts::ChartLoadOptions {
            project_id: PROJECT.to_owned(),
            sandbox: false,
            now: ts(NOW),
            currency: "USD".to_owned(),
            as_of: None,
            sources: fr_db::charts::chart_sources(
                "revenue",
                Some((ts_ms("2026-08-01"), ts_ms("2026-09-01"))),
            ),
        },
    )
    .await
    .expect("load");
    let days = fr_charts::compute_rollup_days(&input, ts_ms("2026-08-01"), ts_ms("2026-09-01"));
    {
        let client = connect(&_database.url()).await.expect("connect");
        client
            .execute(
                "delete from chart_rollup_state where project_id = $1",
                &[&PROJECT],
            )
            .await
            .expect("clear state");
        client
            .execute(
                "insert into chart_rollup_state (project_id, is_sandbox, generation, version, \
                 computed_at, switched_at, viewed_at, updated_at) \
                 values ($1, false, 1, $2, $3, $3, $3, $3)",
                &[&PROJECT, &fr_charts::ROLLUP_VERSION, &ts(NOW)],
            )
            .await
            .expect("state");
        for (day, data) in &days {
            client
                .execute(
                    "insert into chart_rollups (project_id, is_sandbox, generation, day_ms, data) \
                     values ($1, false, 1, $2, $3) on conflict do nothing",
                    &[
                        &PROJECT,
                        day,
                        &serde_json::to_value(data).expect("rollup day"),
                    ],
                )
                .await
                .expect("rollup day");
        }
    }
    let rolled = get(
        &app,
        "/v2/projects/proj_charts_diff/charts/revenue?start_date=2026-08-01&end_date=2026-08-31&realtime=false",
    )
    .await;
    assert_eq!(rolled.status, StatusCode::OK, "{}", rolled.text());
    assert_eq!(
        rolled.headers.get("x-fullrevenue-chart-source").unwrap(),
        "rollups"
    );
    assert_eq!(rolled.json(), live.json());

    // Saved charts: list, create, read, update, delete; the list envelope carries the request path.
    let list = get(&app, "/v2/projects/proj_charts_diff/saved_charts").await;
    assert_eq!(list.status, StatusCode::OK);
    assert_eq!(list.json()["items"].as_array().unwrap().len(), 1);
    assert_eq!(list.json()["items"][0]["id"], "sc_ch_revenue");
    assert_eq!(
        list.json()["url"],
        "/v2/projects/proj_charts_diff/saved_charts"
    );
    let created = call(
        &app,
        Method::POST,
        "/v2/projects/proj_charts_diff/saved_charts",
        ADMIN,
        Some(json!({
            "name": "  Weekly revenue  ",
            "chart_name": "revenue",
            "view": { "start": "2026-08-01", "end": "2026-08-31", "res": "week", "type": "column", "m": "0", "compare": true },
        })),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.text());
    let created_body = created.json();
    let id = created_body["id"].as_str().expect("id").to_owned();
    assert_eq!(created_body["name"], "Weekly revenue");
    assert_eq!(created_body["object"], "saved_chart");
    assert_eq!(created_body["view"]["type"], "column");
    let one = get(
        &app,
        &format!("/v2/projects/proj_charts_diff/saved_charts/{id}"),
    )
    .await;
    assert_eq!(one.json(), created_body);
    let updated = call(
        &app,
        Method::PATCH,
        &format!("/v2/projects/proj_charts_diff/saved_charts/{id}"),
        ADMIN,
        Some(json!({ "name": "Renamed", "view": {} })),
    )
    .await;
    assert_eq!(updated.status, StatusCode::OK, "{}", updated.text());
    assert_eq!(updated.json()["name"], "Renamed");
    assert_eq!(updated.json()["view"], json!({}));
    let deleted = call(
        &app,
        Method::DELETE,
        &format!("/v2/projects/proj_charts_diff/saved_charts/{id}"),
        ADMIN,
        None,
    )
    .await;
    assert_eq!(deleted.status, StatusCode::OK);
    assert_eq!(deleted.json()["object"], "saved_chart");
    assert_eq!(deleted.json()["id"], id);
    let missing = get(
        &app,
        &format!("/v2/projects/proj_charts_diff/saved_charts/{id}"),
    )
    .await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
    assert_eq!(missing.json()["message"], "Saved chart not found.");

    // Annotations: list with its date filter, create, read, update a single day, delete.
    let annotations = get(
        &app,
        "/v2/projects/proj_charts_diff/chart_annotations?start_date=2026-08-21&end_date=2026-08-31",
    )
    .await;
    assert_eq!(annotations.status, StatusCode::OK);
    assert_eq!(annotations.json()["items"].as_array().unwrap().len(), 1);
    assert_eq!(annotations.json()["items"][0]["id"], "chartannot_ch_range");
    let annotation = call(
        &app,
        Method::POST,
        "/v2/projects/proj_charts_diff/chart_annotations",
        ADMIN,
        Some(json!({ "title": "  Pricing change ", "description": "  ", "start_date": "2026-08-25" })),
    )
    .await;
    assert_eq!(
        annotation.status,
        StatusCode::CREATED,
        "{}",
        annotation.text()
    );
    let annotation_body = annotation.json();
    let annotation_id = annotation_body["id"].as_str().expect("id").to_owned();
    assert_eq!(annotation_body["title"], "Pricing change");
    assert_eq!(annotation_body["description"], Value::Null);
    assert_eq!(annotation_body["start_date"], "2026-08-25");
    assert_eq!(annotation_body["end_date"], "2026-08-25");
    assert_eq!(annotation_body["created_by"]["email"], "admin@charts.test");
    assert_eq!(annotation_body["created_by"]["name"], "Ada Admin");
    let updated = call(
        &app,
        Method::PATCH,
        &format!("/v2/projects/proj_charts_diff/chart_annotations/{annotation_id}"),
        ADMIN,
        Some(json!({ "start_date": "2026-08-26", "description": "A note" })),
    )
    .await;
    assert_eq!(updated.status, StatusCode::OK, "{}", updated.text());
    assert_eq!(updated.json()["start_date"], "2026-08-26");
    assert_eq!(updated.json()["end_date"], "2026-08-26");
    assert_eq!(updated.json()["description"], "A note");
    let deleted = call(
        &app,
        Method::DELETE,
        &format!("/v2/projects/proj_charts_diff/chart_annotations/{annotation_id}"),
        ADMIN,
        None,
    )
    .await;
    assert_eq!(deleted.status, StatusCode::OK);
    assert_eq!(deleted.json()["object"], "chart_annotation");
    let missing = get(
        &app,
        &format!("/v2/projects/proj_charts_diff/chart_annotations/{annotation_id}"),
    )
    .await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
    assert_eq!(missing.json()["message"], "Chart annotation not found.");

    // 400s: query and body validation, every message and param compared.
    let cases: &[(&str, &str, &str)] = &[
        (
            "charts/revenue?start_date=2026-13-01",
            "parameter_error",
            "start_date must be a date such as 2026-01-31.",
        ),
        (
            "charts/revenue?start_date=2026-08-31&end_date=2026-08-01",
            "parameter_error",
            "end_date must not be before start_date.",
        ),
        (
            "charts/revenue?start_date=2022-01-01&end_date=2026-08-31&resolution=day",
            "parameter_error",
            "The range has more than 1000 day periods. Use a shorter range or a coarser resolution.",
        ),
        (
            "charts/revenue?currency=zzz",
            "parameter_error",
            "currency must be one of USD, EUR, GBP, AUD, CAD, JPY, BRL, KRW, CNY, MXN, SEK, PLN, NZD, CHF.",
        ),
        (
            "charts/revenue?environment=staging",
            "parameter_error",
            "environment must be production or sandbox.",
        ),
        (
            "charts/revenue?filters=nope",
            "parameter_error",
            "filters is not valid JSON.",
        ),
        (
            "charts/revenue?filters=%5B%7B%22name%22%3A%22bogus%22%2C%22values%22%3A%5B%5D%7D%5D",
            "parameter_error",
            "Filter \"bogus\" is not supported by revenue. Supported filters: app, store, product, product_duration, offering, country, platform, app_version, media_source, campaign, ad_group, keyword, ad, creative, subscription_renewal_cycle_group, offer_type, custom_attribute:<key>.",
        ),
        (
            "charts/revenue?selectors=%7B%22nope%22%3A%22x%22%7D",
            "parameter_error",
            "Selector \"nope\" is not supported by revenue. Supported selectors: revenue_type.",
        ),
        (
            "charts/revenue?segment=bogus",
            "parameter_error",
            "Segment \"bogus\" is not supported by revenue. Supported segments: app, store, product, product_duration, offering, country, platform, app_version, media_source, campaign, ad_group, keyword, ad, creative, subscription_renewal_cycle_group, offer_type, custom_attribute:<key>.",
        ),
        (
            "charts/revenue?limit_num_segments=0",
            "parameter_error",
            "limit_num_segments must be a positive integer.",
        ),
        (
            "charts/revenue?aggregate=sum",
            "parameter_error",
            "aggregate must be average, total or both, comma separated.",
        ),
        (
            "charts/revenue?realtime=yes",
            "parameter_error",
            "realtime must be true or false.",
        ),
        (
            "charts/revenue/options?environment=staging",
            "parameter_error",
            "environment must be production or sandbox.",
        ),
        (
            "charts/revenue/customers?format=xml",
            "parameter_error",
            "format must be json or csv.",
        ),
        (
            "charts/revenue/customers?limit=101",
            "parameter_error",
            "limit must be a whole number from 1 to 100.",
        ),
        (
            "chart_annotations?start_date=2026-02-30",
            "parameter_error",
            "start_date must be a date such as 2026-01-31.",
        ),
    ];
    let unknown_chart = get(
        &app,
        "/v2/projects/proj_charts_diff/charts/nope?start_date=2026-08-01",
    )
    .await;
    assert_eq!(unknown_chart.status, StatusCode::NOT_FOUND);
    assert_eq!(unknown_chart.json()["type"], "resource_missing");
    assert_eq!(unknown_chart.json()["param"], "chart_name");
    assert_eq!(
        unknown_chart.json()["message"],
        "Chart not found. Charts: see https://github.com/fullappio/fullrevenue/blob/main/apps/site-rust/static/docs/guides/charts.md."
    );
    for (path, kind, message) in cases {
        let answer = get(&app, &format!("/v2/projects/proj_charts_diff/{path}")).await;
        assert_eq!(
            answer.status,
            StatusCode::BAD_REQUEST,
            "{path}: {}",
            answer.text()
        );
        assert_eq!(answer.json()["type"], *kind, "{path}");
        assert_eq!(answer.json()["message"], *message, "{path}");
    }

    // Body validation: zod messages with the failing path.
    let body_cases: &[(Method, &str, Value, &str, &str)] = &[
        (
            Method::POST,
            "/v2/projects/proj_charts_diff/saved_charts",
            json!({ "name": "x" }),
            "chart_name",
            "chart_name: Required",
        ),
        (
            Method::POST,
            "/v2/projects/proj_charts_diff/saved_charts",
            json!({ "name": "  ", "chart_name": "revenue" }),
            "name",
            "name: String must contain at least 1 character(s)",
        ),
        (
            Method::POST,
            "/v2/projects/proj_charts_diff/saved_charts",
            json!({ "name": "x", "chart_name": "nope" }),
            "chart_name",
            "chart_name is not a chart. Charts: see https://github.com/fullappio/fullrevenue/blob/main/apps/site-rust/static/docs/guides/charts.md.",
        ),
        (
            Method::POST,
            "/v2/projects/proj_charts_diff/saved_charts",
            json!({ "name": "x", "chart_name": "revenue", "extra": 1 }),
            "",
            "Unrecognized key(s) in object: 'extra'",
        ),
        (
            Method::POST,
            "/v2/projects/proj_charts_diff/saved_charts",
            json!({ "name": "x", "chart_name": "revenue", "view": { "env": "prod" } }),
            "view.env",
            "view.env: Invalid enum value. Expected 'production' | 'sandbox', received 'prod'",
        ),
        (
            Method::POST,
            "/v2/projects/proj_charts_diff/saved_charts",
            json!({ "name": "x", "chart_name": "revenue", "view": { "m": "123" } }),
            "view.m",
            "view.m: Invalid",
        ),
        (
            Method::POST,
            "/v2/projects/proj_charts_diff/chart_annotations",
            json!({ "title": "x", "start_date": "2026-02-30" }),
            "start_date",
            "start_date: is not a real day",
        ),
        (
            Method::POST,
            "/v2/projects/proj_charts_diff/chart_annotations",
            json!({ "title": "x", "start_date": "2026-08-31", "end_date": "2026-08-01" }),
            "end_date",
            "end_date must not be before start_date.",
        ),
        (
            Method::PATCH,
            "/v2/projects/proj_charts_diff/chart_annotations/chartannot_ch_range",
            json!({ "start_date": "2026-08-23" }),
            "start_date",
            "end_date must not be before start_date.",
        ),
    ];
    for (method, path, body, param, message) in body_cases {
        let answer = call(&app, method.clone(), path, ADMIN, Some(body.clone())).await;
        assert_eq!(
            answer.status,
            StatusCode::BAD_REQUEST,
            "{path}: {}",
            answer.text()
        );
        assert_eq!(answer.json()["message"], *message, "{path}");
        if param.is_empty() {
            assert!(answer.json().get("param").is_none(), "{path}");
        } else {
            assert_eq!(answer.json()["param"], *param, "{path}");
        }
    }

    // 401/403/404: no cookie, expired session, viewer write, member (no read), another project.
    let unauthenticated = call(
        &app,
        Method::GET,
        "/v2/projects/proj_charts_diff/charts/revenue",
        "",
        None,
    )
    .await;
    assert_eq!(unauthenticated.status, StatusCode::UNAUTHORIZED);
    assert_eq!(
        unauthenticated.json()["message"],
        "Missing API key. Send Authorization: Bearer <secret key>."
    );
    let expired = call(
        &app,
        Method::GET,
        "/v2/projects/proj_charts_diff/charts/revenue",
        "fr_session=sess_ch_expired",
        None,
    )
    .await;
    assert_eq!(expired.status, StatusCode::UNAUTHORIZED);
    let viewer_write = call(
        &app,
        Method::POST,
        "/v2/projects/proj_charts_diff/saved_charts",
        "fr_session=sess_ch_viewer",
        Some(json!({ "name": "x", "chart_name": "revenue" })),
    )
    .await;
    assert_eq!(viewer_write.status, StatusCode::FORBIDDEN);
    assert_eq!(
        viewer_write.json()["message"],
        "Your role in this project (viewer) does not allow this. Ask a project admin."
    );
    let member = call(
        &app,
        Method::GET,
        "/v2/projects/proj_charts_diff/charts/revenue",
        "fr_session=sess_ch_member",
        None,
    )
    .await;
    assert_eq!(member.status, StatusCode::FORBIDDEN);
    let outsider = call(
        &app,
        Method::GET,
        "/v2/projects/proj_charts_diff/charts/revenue",
        "fr_session=sess_ch_outsider",
        None,
    )
    .await;
    assert_eq!(outsider.status, StatusCode::NOT_FOUND);
    let key_read = call_key(
        &app,
        "sk_chr_test",
        "/v2/projects/proj_charts_diff/charts/revenue",
    )
    .await;
    assert_eq!(key_read.status, StatusCode::OK);
    let write_key = call_key(
        &app,
        "sk_chw_test",
        "/v2/projects/proj_charts_diff/charts/revenue",
    )
    .await;
    assert_eq!(write_key.status, StatusCode::OK);
    let none_key = call_key(
        &app,
        "sk_chn_test",
        "/v2/projects/proj_charts_diff/charts/revenue",
    )
    .await;
    assert_eq!(none_key.status, StatusCode::FORBIDDEN);
    assert_eq!(
        none_key.json()["message"],
        "This API key is missing the permission(s): charts_metrics:charts:read."
    );
    let other_key = call_key(
        &app,
        "sk_cho_test",
        "/v2/projects/proj_charts_diff/charts/revenue",
    )
    .await;
    assert_eq!(other_key.status, StatusCode::NOT_FOUND);

    // A key without the customer scope cannot read the drill-down.
    let customers_key = call_key(
        &app,
        "sk_chw_test",
        "/v2/projects/proj_charts_diff/charts/revenue/customers",
    )
    .await;
    assert_eq!(customers_key.status, StatusCode::FORBIDDEN);
    assert_eq!(
        customers_key.json()["message"],
        "This API key is missing the permission(s): customer_information:customers:read."
    );

    let _ = state;
}

async fn call_key(app: &Router, key: &str, path: &str) -> Answer {
    let request = Request::builder()
        .method(Method::GET)
        .uri(path)
        .header("authorization", format!("Bearer {key}"));
    let response = app
        .clone()
        .oneshot(request.body(Body::empty()).expect("request"))
        .await
        .expect("response");
    let status = response.status();
    let headers = response.headers().clone();
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body")
        .to_vec();
    Answer {
        status,
        headers,
        body,
    }
}

fn ts_ms(day: &str) -> i64 {
    ts(&format!("{day}T00:00:00Z")).timestamp_millis()
}
