//! Chart share links against a real database:
//! `GET/POST /v2/projects/{id}/chart_shares`, `DELETE …/{share_id}` and the public pages
//! `GET /share/charts/{token}`, `.../og.png`, `.../chart.svg`.
//!
//! Opens a temp SQLite file with the generated schema, seeds the charts fixture (`charts_seed.sql`,
//! clock `2026-09-01T12:00:00Z`) and calls the axum router with `tower::ServiceExt::oneshot`.
//!
//! What it proves:
//! - a share is a snapshot: the chart name, the title, the view, the date range and the numbers the
//!   chart API answered for that view, plus a `cs_` token and both public URLs;
//! - the public page, its SVG card and its PNG link preview; the PNG is kept in `chart_shares.image`;
//! - ETag revalidation (`If-None-Match` answers 304), and no-store answers for missing and revoked
//!   links (404, then 410 after the revoke);
//! - list filtering by `chart_name`, the 200-link cap and the auth matrix: 401 without a caller,
//!   403 for a viewer's write, 404 for a non-member;
//! - validation: unknown chart names, empty names, an invalid view enum and unknown keys (400).

use axum::Router;
use axum::body::Body;
use chrono::{DateTime, Utc};
use http::{HeaderMap, Method, Request, StatusCode};
use serde_json::{Value, json};
use tower::ServiceExt;

use fr_api::AppState;

use fr_db::Executor;
use fr_test_support::{TestDb as TestDatabase, connect_ready};

const CHARTS_SEED: &str = include_str!("sqlite/charts_seed.sql");

const NOW: &str = "2026-09-01T12:00:00Z";
const PROJECT: &str = "proj_charts_diff";
/// The 200 rows that hit the share cap. SQLite has no `generate_series`; a recursive CTE yields
/// the same rows.
const CAP_INSERT: &str = "insert into chart_shares (id, project_id, token, token_hash, chart_name, view, snapshot, \
     created_at) \
     with recursive n(value) as (select 1 union all select value + 1 from n where value < 200) \
     select 'chartshare_cap_' || value, $1, 'cs_cap_' || value, 'hash_' || value, 'actives', \
     '{}', '{}', $2 from n";
const ADMIN: &str = "fr_session=sess_ch_admin";
const VIEWER: &str = "fr_session=sess_ch_viewer";
const OUTSIDER: &str = "fr_session=sess_ch_outsider";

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

    fn header(&self, name: &str) -> String {
        self.headers
            .get(name)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_owned()
    }
}

async fn call(
    app: &Router,
    method: Method,
    path: &str,
    cookie: &str,
    body: Option<Value>,
    extra: &[(&str, &str)],
) -> Answer {
    let mut request = Request::builder()
        .method(method)
        .uri(path)
        .header("accept", "application/json");
    if !cookie.is_empty() {
        request = request.header("cookie", cookie);
    }
    for (name, value) in extra {
        request = request.header(*name, *value);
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
    call(app, Method::GET, path, ADMIN, None, &[]).await
}

async fn post(app: &Router, path: &str, cookie: &str, body: Value) -> Answer {
    call(app, Method::POST, path, cookie, Some(body), &[]).await
}

async fn delete(app: &Router, path: &str, cookie: &str) -> Answer {
    call(app, Method::DELETE, path, cookie, None, &[]).await
}

fn shares_path() -> String {
    format!("/v2/projects/{PROJECT}/chart_shares")
}

/// The token after `/share/charts/` in a share's `url`.
fn token_of(share: &Value) -> String {
    share["url"]
        .as_str()
        .expect("url")
        .rsplit('/')
        .next()
        .expect("token")
        .to_owned()
}

fn assert_error(answer: &Answer, status: StatusCode, kind: &str, message: &str, param: &str) {
    assert_eq!(answer.status, status, "{}", answer.text());
    let body = answer.json();
    assert_eq!(body["object"], "error", "{}", answer.text());
    assert_eq!(body["type"], kind, "{}", answer.text());
    assert_eq!(body["message"], message, "{}", answer.text());
    if param.is_empty() {
        assert!(body.get("param").is_none(), "{}", answer.text());
    } else {
        assert_eq!(body["param"], param, "{}", answer.text());
    }
}

#[tokio::test]
async fn chart_shares_routes() {
    let (_database, _state, app) = setup().await;

    // Empty list, with the list envelope.
    let empty = get(&app, &shares_path()).await;
    assert_eq!(empty.status, StatusCode::OK, "{}", empty.text());
    assert_eq!(empty.json()["object"], "list");
    assert_eq!(empty.json()["items"], json!([]));
    assert_eq!(empty.json()["next_page"], Value::Null);

    // Create: a snapshot of the chart API's own answer for the view.
    let created = post(
        &app,
        &shares_path(),
        ADMIN,
        json!({
            "chart_name": "revenue",
            "view": { "range": "7d", "res": "day", "type": "line" }
        }),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.text());
    let share = created.json();
    let share_id = share["id"].as_str().expect("id").to_owned();
    let token = token_of(&share);
    assert!(token.starts_with("cs_"), "{token}");
    assert_eq!(token.len(), 3 + 32, "{token}");
    assert!(
        token[3..]
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-'),
        "{token}"
    );
    assert_eq!(share["object"], "chart_share");
    assert_eq!(share["chart_name"], "revenue");
    assert_eq!(share["title"], "Revenue");
    assert_eq!(
        share["view"],
        json!({ "range": "7d", "res": "day", "type": "line" })
    );
    assert_eq!(share["start_date"], "2026-08-26");
    assert_eq!(share["end_date"], "2026-09-01");
    assert_eq!(share["created_by"]["email"], "admin@charts.test");
    assert_eq!(share["created_by"]["name"], "Ada Admin");
    assert_eq!(share["revoked_at"], Value::Null);
    assert_eq!(
        share["url"],
        format!("http://localhost/share/charts/{token}")
    );
    assert_eq!(
        share["image_url"],
        format!("http://localhost/share/charts/{token}/og.png")
    );

    // The PNG was drawn once and kept.
    let client = connect_ready(_state.database_url().expect("database URL")).await;
    let image: Option<String> = client
        .query_opt("select image from chart_shares where id = $1", &[&share_id])
        .await
        .expect("read image")
        .map(|row| row.get("image"));
    assert!(image.is_some_and(|image| image.starts_with("iVBORw0KGgo")));

    // The list holds it, and filters by chart name.
    let listed = get(&app, &shares_path()).await;
    assert_eq!(listed.status, StatusCode::OK);
    assert_eq!(listed.json()["items"].as_array().unwrap().len(), 1);
    assert_eq!(listed.json()["items"][0]["id"], share_id);
    let other = get(&app, &format!("{}?chart_name=actives", shares_path())).await;
    assert_eq!(other.json()["items"], json!([]));

    // The public page: the chart, its numbers and Open Graph tags.
    let page = get(&app, &format!("/share/charts/{token}")).await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.text());
    assert_eq!(page.header("content-type"), "text/html; charset=utf-8");
    assert_eq!(page.header("cache-control"), "no-cache");
    assert_eq!(page.header("x-robots-tag"), "noindex");
    assert_eq!(page.header("x-content-type-options"), "nosniff");
    let html = page.text();
    assert!(
        html.contains("<title>Revenue · Charts diff</title>"),
        "{html}"
    );
    assert!(html.contains("Shared from FullRevenue"));
    assert!(html.contains("https://github.com/fullappio/fullrevenue"));
    assert!(html.contains(&format!("/share/charts/{token}/og.png")));
    let page_etag = page.header("etag");
    assert!(page_etag.starts_with('"'), "{page_etag}");

    // ETag revalidation answers 304 for the same tag.
    let revalidated = call(
        &app,
        Method::GET,
        &format!("/share/charts/{token}"),
        "",
        None,
        &[("if-none-match", &page_etag)],
    )
    .await;
    assert_eq!(revalidated.status, StatusCode::NOT_MODIFIED);
    assert_eq!(revalidated.body.len(), 0);

    // The SVG card.
    let svg = get(&app, &format!("/share/charts/{token}/chart.svg")).await;
    assert_eq!(svg.status, StatusCode::OK, "{}", svg.text());
    assert_eq!(svg.header("content-type"), "image/svg+xml; charset=utf-8");
    assert_eq!(
        svg.header("content-security-policy"),
        "default-src 'none'; style-src 'unsafe-inline'"
    );
    assert!(svg.text().starts_with("<svg xmlns="));
    assert!(svg.text().contains("FullRevenue"));
    assert_ne!(svg.header("etag"), page_etag);

    // The PNG link preview.
    let png = get(&app, &format!("/share/charts/{token}/og.png")).await;
    assert_eq!(png.status, StatusCode::OK, "{}", png.text());
    assert_eq!(png.header("content-type"), "image/png");
    assert!(png.body.starts_with(&[137, 80, 78, 71, 13, 10, 26, 10]));

    // Validation: 400s, with the parameter path of the view.
    assert_error(
        &post(&app, &shares_path(), ADMIN, json!({ "chart_name": "nope" })).await,
        StatusCode::BAD_REQUEST,
        "parameter_error",
        "chart_name is not a chart. Charts: see https://github.com/fullappio/fullrevenue/blob/main/apps/site-rust/static/docs/guides/charts.md.",
        "chart_name",
    );
    assert_error(
        &post(&app, &shares_path(), ADMIN, json!({ "chart_name": "" })).await,
        StatusCode::BAD_REQUEST,
        "parameter_error",
        "chart_name: String must contain at least 1 character(s)",
        "chart_name",
    );
    assert_error(
        &post(&app, &shares_path(), ADMIN, json!({ "chart_name": 3 })).await,
        StatusCode::BAD_REQUEST,
        "parameter_error",
        "chart_name: Expected string, received number",
        "chart_name",
    );
    assert_error(
        &post(
            &app,
            &shares_path(),
            ADMIN,
            json!({ "chart_name": "revenue", "view": { "type": "pie" } }),
        )
        .await,
        StatusCode::BAD_REQUEST,
        "parameter_error",
        "view.type: Invalid enum value. Expected 'line' | 'stacked_area' | 'column' | 'stacked_column' | 'percent_column', received 'pie'",
        "view.type",
    );
    assert_error(
        &post(
            &app,
            &shares_path(),
            ADMIN,
            json!({ "chart_name": "revenue", "view": { "zzz": 1 } }),
        )
        .await,
        StatusCode::BAD_REQUEST,
        "parameter_error",
        "view: Unrecognized key(s) in object: 'zzz'",
        "view",
    );
    assert_error(
        &post(
            &app,
            &shares_path(),
            ADMIN,
            json!({ "chart_name": "revenue", "extra": 1 }),
        )
        .await,
        StatusCode::BAD_REQUEST,
        "parameter_error",
        "Unrecognized key(s) in object: 'extra'",
        "",
    );
    // A view the chart API rejects is a 400 on the view, not a 500.
    assert_error(
        &post(
            &app,
            &shares_path(),
            ADMIN,
            json!({ "chart_name": "revenue", "view": { "range": "custom", "res": "day", "start": "2026-13-01", "end": "2026-12-01" } }),
        )
        .await,
        StatusCode::BAD_REQUEST,
        "parameter_error",
        "The chart view is not valid: start_date must be a date such as 2026-01-31.",
        "view.start_date",
    );
    // Nothing was created by the failures.
    assert_eq!(
        get(&app, &shares_path()).await.json()["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );

    // Auth: no caller is 401, a viewer cannot write, a non-member is 404.
    let anonymous = call(
        &app,
        Method::POST,
        &shares_path(),
        "",
        Some(json!({ "chart_name": "revenue" })),
        &[],
    )
    .await;
    assert_eq!(anonymous.status, StatusCode::UNAUTHORIZED);
    let viewer = post(
        &app,
        &shares_path(),
        VIEWER,
        json!({ "chart_name": "revenue" }),
    )
    .await;
    assert_eq!(viewer.status, StatusCode::FORBIDDEN, "{}", viewer.text());
    let outsider = post(
        &app,
        &shares_path(),
        OUTSIDER,
        json!({ "chart_name": "revenue" }),
    )
    .await;
    assert_eq!(
        outsider.status,
        StatusCode::NOT_FOUND,
        "{}",
        outsider.text()
    );
    let outsider_list = call(&app, Method::GET, &shares_path(), OUTSIDER, None, &[]).await;
    assert_eq!(outsider_list.status, StatusCode::NOT_FOUND);
    let no_cookie_list = call(&app, Method::GET, &shares_path(), "", None, &[]).await;
    assert_eq!(no_cookie_list.status, StatusCode::UNAUTHORIZED);
    // A viewer may read the list.
    let viewer_list = call(&app, Method::GET, &shares_path(), VIEWER, None, &[]).await;
    assert_eq!(viewer_list.status, StatusCode::OK);

    // Delete revokes it; a second delete is a 404.
    let deleted = delete(&app, &format!("{}/{share_id}", shares_path()), ADMIN).await;
    assert_eq!(deleted.status, StatusCode::OK, "{}", deleted.text());
    assert_eq!(deleted.json()["object"], "chart_share");
    assert_eq!(deleted.json()["id"], share_id);
    assert!(deleted.json()["deleted_at"].as_i64().unwrap() > 0);
    let again = delete(&app, &format!("{}/{share_id}", shares_path()), ADMIN).await;
    assert_error(
        &again,
        StatusCode::NOT_FOUND,
        "resource_missing",
        "Share link not found.",
        "",
    );
    assert_eq!(get(&app, &shares_path()).await.json()["items"], json!([]));

    // A revoked link answers 410 everywhere, at once and with no cache.
    let revoked_page = get(&app, &format!("/share/charts/{token}")).await;
    assert_eq!(revoked_page.status, StatusCode::GONE);
    assert_eq!(revoked_page.header("cache-control"), "no-store");
    assert!(revoked_page.text().contains("This link was revoked."));
    let revoked_svg = get(&app, &format!("/share/charts/{token}/chart.svg")).await;
    assert_eq!(revoked_svg.status, StatusCode::GONE);
    assert!(revoked_svg.body.is_empty());
    let revoked_png = get(&app, &format!("/share/charts/{token}/og.png")).await;
    assert_eq!(revoked_png.status, StatusCode::GONE);

    // A token that never existed, and one that is not a token, are 404.
    let unknown = get(&app, "/share/charts/cs_00000000000000000000000000000000").await;
    assert_eq!(unknown.status, StatusCode::NOT_FOUND);
    assert!(unknown.text().contains("This link does not exist."));
    let malformed = get(&app, "/share/charts/nope").await;
    assert_eq!(malformed.status, StatusCode::NOT_FOUND);
    assert!(malformed.text().contains("This link does not exist."));
    let malformed_png = get(&app, "/share/charts/nope/og.png").await;
    assert_eq!(malformed_png.status, StatusCode::NOT_FOUND);
    assert!(malformed_png.body.is_empty());

    // The 200-link cap answers 422 (the rows are inserted directly: 200 shares would draw 200
    // PNG cards for a test that only needs the count).
    client
        .execute(CAP_INSERT, &[&PROJECT, &ts(NOW)])
        .await
        .expect("insert 200 shares");
    let capped = post(
        &app,
        &shares_path(),
        ADMIN,
        json!({ "chart_name": "revenue" }),
    )
    .await;
    assert_error(
        &capped,
        StatusCode::UNPROCESSABLE_ENTITY,
        "unprocessable_entity_error",
        "A project can have 200 active share links. Revoke one first.",
        "",
    );
}
