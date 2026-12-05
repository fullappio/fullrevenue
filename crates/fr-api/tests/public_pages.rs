//! The public pages against a real database: the asset CDN, Verified Metrics and the first-sale
//! share card.
//!
//! Opens a temp SQLite file with the generated schema, seeds a project with one uploaded asset, one
//! verified page, a published metrics row set and one first-sale card, then calls the full axum
//! router.
//!
//! What it proves: the immutable asset answers (content type, `ETag`, 304, width/height headers,
//! sandbox CSP), the icon PNG/SVG set, config blobs, the published-only Verified Metrics JSON, HTML,
//! PNG (1200x630) and icon with the numbers-derived ETag, and both first-sale card shapes.

use axum::Router;
use axum::body::Body;
use chrono::{DateTime, Utc};
use http::{Method, Request, StatusCode, header};
use serde_json::{Value, json};
use tower::ServiceExt;

use fr_api::AppState;
use fr_db::Client;
use fr_db::Executor;

use fr_test_support::{TestDb as TestDatabase, connect_ready};

const NOW: &str = "2026-09-01T12:00:00Z";
const PROJECT: &str = "proj_pub";
const HOST: &str = "api.test";

fn ts(value: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(value)
        .unwrap_or_else(|error| panic!("{value}: {error}"))
        .with_timezone(&Utc)
}

fn base64(value: &[u8]) -> String {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.encode(value)
}

async fn seed(client: &Client) {
    client
        .execute(
            "insert into projects (id, name) values ($1, $2)",
            &[&PROJECT, &"Public pages"],
        )
        .await
        .expect("insert project");
    client
        .execute(
            "insert into media_assets (id, project_id, kind, object_name, original_name, \
             content_type, size, width, height, data_base64) \
             values ($1, $2, 'image', $3, $4, $5, $6, $7, $8, $9)",
            &[
                &"ast_hero",
                &PROJECT,
                &"hero.png",
                &"hero.png",
                &"image/png",
                &3_i32,
                &640_i32,
                &480_i32,
                &base64(b"abc"),
            ],
        )
        .await
        .expect("insert asset");
    client
        .execute(
            "insert into media_assets (id, project_id, kind, object_name, original_name, \
             content_type, size, data_base64) values ($1, $2, 'image', $3, $4, $5, $6, $7)",
            &[
                &"ast_icon",
                &PROJECT,
                &"icon.png",
                &"icon.png",
                &"image/png",
                &3_i32,
                &base64(b"xyz"),
            ],
        )
        .await
        .expect("insert icon asset");
    client
        .execute(
            "insert into config_blobs (ref, data) values ($1, $2)",
            &[&"blob_ref_1", &"{\"a\":1}"],
        )
        .await
        .expect("insert blob");
    client
        .execute(
            "insert into apps (id, project_id, name, type, public_key) values ($1, $2, $3, $4, $5)",
            &[
                &"app_pub",
                &PROJECT,
                &"Scanner iOS",
                &"app_store",
                &"appl_pub",
            ],
        )
        .await
        .expect("insert app");
    client
        .execute(
            "insert into products (id, project_id, app_id, store_identifier, type, duration) \
             values ($1, $2, $3, $4, $5, $6)",
            &[
                &"prod_pub",
                &PROJECT,
                &"app_pub",
                &"monthly",
                &"subscription",
                &"P1M",
            ],
        )
        .await
        .expect("insert product");
    client
        .execute(
            "insert into customers (id, project_id, original_app_user_id, first_seen, last_seen) \
             values ($1, $2, $3, $4, $5)",
            &[
                &"cus_pub",
                &PROJECT,
                &"user_pub",
                &ts("2026-08-10T10:00:00Z"),
                &ts("2026-08-31T12:00:00Z"),
            ],
        )
        .await
        .expect("insert customer");
    client
        .execute(
            "insert into subscriptions (id, project_id, customer_id, app_id, store, store_key, \
             product_identifier, purchase_date, original_purchase_date, expires_date, period_type, \
             ownership_type, price_amount, price_currency) \
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14)",
            &[
                &"sub_pub",
                &PROJECT,
                &"cus_pub",
                &"app_pub",
                &"app_store",
                &"1001",
                &"monthly",
                &ts("2026-08-01T00:00:00Z"),
                &ts("2026-08-01T00:00:00Z"),
                &ts("2027-08-01T00:00:00Z"),
                &"normal",
                &"purchased",
                &9.99_f64,
                &"USD",
            ],
        )
        .await
        .expect("insert subscription");
    client
        .execute(
            "insert into transactions (id, project_id, customer_id, app_id, store, \
             store_transaction_id, product_identifier, kind, purchased_at, revenue_usd, is_sandbox) \
             values ($1, $2, $3, null, $4, $5, $6, $7, $8, $9, false)",
            &[
                &"txn_pub",
                &PROJECT,
                &"cus_pub",
                &"app_store",
                &"1001",
                &"monthly",
                &"purchase",
                &ts("2026-08-20T00:00:00Z"),
                &9.99_f64,
            ],
        )
        .await
        .expect("insert transaction");
    let metrics = json!([
        { "id": "mrr", "visible": true },
        { "id": "revenue", "visible": true },
        { "id": "active_subscriptions", "visible": true },
        { "id": "active_trials", "visible": false },
        { "id": "new_customers", "visible": true },
        { "id": "active_users", "visible": false },
    ]);
    client
        .execute(
            "insert into verified_pages (project_id, slug, display_name, chart_type, metrics, \
             show_icon, icon_asset_id, show_store_links, app_store_url, play_store_url, status) \
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)",
            &[
                &PROJECT,
                &"scanner",
                &"Scanner Pro",
                &"number_sparkline",
                &metrics,
                &true,
                &"ast_icon",
                &true,
                &"https://apps.apple.com/app/id123",
                &"https://play.google.com/store/apps/details?id=com.example",
                &"published",
            ],
        )
        .await
        .expect("insert verified page");
    client
        .execute(
            "insert into projects (id, name) values ($1, $2)",
            &[&"proj_draft", &"Draft page"],
        )
        .await
        .expect("insert draft project");
    client
        .execute(
            "insert into verified_pages (project_id, slug, display_name, metrics, status) \
             values ($1, $2, $3, $4, $5)",
            &[
                &"proj_draft",
                &"draft",
                &"Draft",
                &json!([]),
                &"never_published",
            ],
        )
        .await
        .expect("insert draft page");
    client
        .execute(
            "insert into ai_share_cards (id, project_id, kind, data) values ($1, $2, $3, $4)",
            &[
                &"fs_abcdefghijklmnopqrstuvwx",
                &PROJECT,
                &"first_sale",
                &json!({
                    "project_name": "Scanner Pro",
                    "product": "monthly",
                    "store": "app_store",
                    "country": "US",
                    "amount": 9.99,
                    "currency": "USD",
                    "revenue_usd": 9.99,
                    "purchased_at": 1_787_000_000_000_i64,
                }),
            ],
        )
        .await
        .expect("insert card");
}

async fn setup() -> (TestDatabase, Router) {
    let database = TestDatabase::start("").await;
    let client = connect_ready(&database.url()).await;
    seed(&client).await;
    drop(client);
    let state = AppState::with_clock(database.url(), ts(NOW));
    let app = fr_api::router_with_state(state);
    (database, app)
}

struct Answer {
    status: StatusCode,
    headers: http::HeaderMap,
    body: Vec<u8>,
}

impl Answer {
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).expect("JSON body")
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
}

async fn call(app: &Router, path: &str, extra: &[(&str, &str)]) -> Answer {
    let mut request = Request::builder()
        .method(Method::GET)
        .uri(path)
        .header(header::HOST, HOST);
    for (name, value) in extra {
        request = request.header(*name, *value);
    }
    let response = app
        .clone()
        .oneshot(request.body(Body::empty()).expect("request"))
        .await
        .expect("response");
    Answer {
        status: response.status(),
        headers: response.headers().clone(),
        body: axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("body")
            .to_vec(),
    }
}

#[tokio::test]
async fn assets_and_icons_are_immutable_with_etags() {
    let (_database, app) = setup().await;

    let icon_png = call(&app, "/assets/icons/check.png", &[]).await;
    assert_eq!(icon_png.status, StatusCode::OK);
    assert_eq!(icon_png.headers[header::CONTENT_TYPE], "image/png");
    assert_eq!(icon_png.headers[header::ETAG], "\"icon-check-1\"");
    assert_eq!(
        icon_png.headers[header::CACHE_CONTROL],
        "public, max-age=31536000, immutable"
    );
    assert_eq!(icon_png.body[..8], [137, 80, 78, 71, 13, 10, 26, 10]);
    let etag = icon_png.headers[header::ETAG].to_str().unwrap().to_owned();
    let cached = call(
        &app,
        "/assets/icons/check.png",
        &[(header::IF_NONE_MATCH.as_str(), &etag)],
    )
    .await;
    assert_eq!(cached.status, StatusCode::NOT_MODIFIED);
    assert!(cached.body.is_empty());

    // `.heic`/`.webp` names serve the same PNG bytes; `.svg` serves the SVG.
    let webp = call(&app, "/assets/icons/check.webp", &[]).await;
    assert_eq!(webp.headers[header::CONTENT_TYPE], "image/png");
    assert_eq!(webp.body, icon_png.body);
    let svg = call(&app, "/assets/icons/check.svg", &[]).await;
    assert_eq!(svg.headers[header::CONTENT_TYPE], "image/svg+xml");
    assert_eq!(svg.headers[header::ETAG], "\"icon-check-svg-1\"");
    assert!(
        svg.text()
            .starts_with("<svg xmlns=\"http://www.w3.org/2000/svg\"")
    );

    let unknown = call(&app, "/assets/icons/nope.png", &[]).await;
    assert_eq!(unknown.status, StatusCode::NOT_FOUND);
    assert_eq!(
        unknown.json(),
        json!({
            "object": "error",
            "type": "resource_missing",
            "message": "Icon not found. Icons: see https://github.com/fullappio/fullrevenue/blob/main/apps/site-rust/static/docs/guides/paywalls.md#icons.",
        })
    );

    let asset = call(&app, "/assets/proj_pub/hero.png", &[]).await;
    assert_eq!(asset.status, StatusCode::OK);
    assert_eq!(asset.body, b"abc");
    assert_eq!(asset.headers[header::CONTENT_TYPE], "image/png");
    assert_eq!(asset.headers[header::ETAG], "\"ast_hero\"");
    assert_eq!(asset.headers["x-image-width"], "640");
    assert_eq!(asset.headers["x-image-height"], "480");
    assert!(
        asset.headers[header::CONTENT_SECURITY_POLICY]
            .to_str()
            .unwrap()
            .contains("sandbox")
    );

    let missing_asset = call(&app, "/assets/proj_pub/nope.png", &[]).await;
    assert_eq!(missing_asset.status, StatusCode::NOT_FOUND);
    assert_eq!(missing_asset.json()["message"], "Asset not found.");

    let blob = call(&app, "/blobs/blob_ref_1", &[]).await;
    assert_eq!(blob.status, StatusCode::OK);
    assert_eq!(blob.text(), "{\"a\":1}");
    assert_eq!(blob.headers[header::CONTENT_TYPE], "application/json");
    assert_eq!(blob.headers[header::ETAG], "\"blob_ref_1\"");
    let missing_blob = call(&app, "/blobs/nope", &[]).await;
    assert_eq!(missing_blob.json()["message"], "Blob not found.");
}

#[tokio::test]
async fn verified_metrics_page_json_html_png_and_icon() {
    let (_database, app) = setup().await;

    let json_answer = call(&app, "/verified/scanner/metrics.json", &[]).await;
    assert_eq!(json_answer.status, StatusCode::OK);
    let body = json_answer.json();
    assert_eq!(body["object"], "verified_metrics_page");
    assert_eq!(body["url"], format!("https://{HOST}/verified/scanner"));
    assert_eq!(body["slug"], "scanner");
    assert_eq!(body["display_name"], "Scanner Pro");
    assert_eq!(body["chart_type"], "number_sparkline");
    assert_eq!(body["computed_at"], 1_788_264_000_000_i64);
    assert_eq!(
        body["store_links"],
        json!({
            "app_store": "https://apps.apple.com/app/id123",
            "play_store": "https://play.google.com/store/apps/details?id=com.example",
        })
    );
    assert_eq!(
        body["icon_url"],
        format!("https://{HOST}/verified/scanner/icon?v=ast_icon")
    );
    let metrics = body["metrics"].as_array().expect("metrics");
    assert_eq!(metrics.len(), 4);
    let ids: Vec<&str> = metrics
        .iter()
        .map(|metric| metric["id"].as_str().unwrap())
        .collect();
    assert_eq!(
        ids,
        ["mrr", "revenue", "active_subscriptions", "new_customers"]
    );
    assert_eq!(metrics[0]["name"], "MRR");
    assert_eq!(metrics[0]["unit"], "$");
    assert_eq!(metrics[0]["value"], 9.99);
    assert_eq!(metrics[1]["value"], 9.99);
    assert_eq!(metrics[2]["value"], 1.0);
    assert_eq!(metrics[0]["sparkline"].as_array().unwrap().len(), 28);
    assert_eq!(metrics[0]["history"], json!([]));

    // The ETag follows the numbers: the second read is a 304.
    let etag = json_answer.headers[header::ETAG]
        .to_str()
        .unwrap()
        .to_owned();
    assert!(etag.starts_with('"') && etag.ends_with('"'));
    let cached = call(
        &app,
        "/verified/scanner/metrics.json",
        &[(header::IF_NONE_MATCH.as_str(), &etag)],
    )
    .await;
    assert_eq!(cached.status, StatusCode::NOT_MODIFIED);

    let page = call(&app, "/verified/scanner", &[]).await;
    assert_eq!(page.status, StatusCode::OK);
    assert_eq!(
        page.headers[header::CONTENT_TYPE],
        "text/html; charset=utf-8"
    );
    let html = page.text();
    assert!(html.contains("<title>Scanner Pro: verified metrics</title>"));
    assert!(html.contains(&format!(
        "<link rel=\"canonical\" href=\"https://{HOST}/verified/scanner\">"
    )));
    assert!(html.contains(">9.99<") || html.contains(">$10<"), "{html}");
    assert!(html.contains("Verified by FullRevenue"));
    assert!(
        page.headers[header::CONTENT_SECURITY_POLICY]
            .to_str()
            .unwrap()
            .contains("default-src 'none'")
    );

    let png = call(&app, "/verified/scanner/og.png", &[]).await;
    assert_eq!(png.status, StatusCode::OK);
    assert_eq!(png.headers[header::CONTENT_TYPE], "image/png");
    assert_eq!(png.body[..8], [137, 80, 78, 71, 13, 10, 26, 10]);
    // The IHDR chunk carries the 1200x630 size.
    assert_eq!(&png.body[16..20], &1200_u32.to_be_bytes());
    assert_eq!(&png.body[20..24], &630_u32.to_be_bytes());

    let icon = call(&app, "/verified/scanner/icon", &[]).await;
    assert_eq!(icon.status, StatusCode::OK);
    assert_eq!(icon.body, b"xyz");
    assert_eq!(icon.headers[header::CONTENT_TYPE], "image/png");
    assert_eq!(icon.headers[header::ETAG], "\"ast_icon\"");

    // Only published pages answer.
    let draft = call(&app, "/verified/draft/metrics.json", &[]).await;
    assert_eq!(draft.status, StatusCode::NOT_FOUND);
    assert_eq!(
        draft.json(),
        json!({
            "object": "error",
            "type": "resource_missing",
            "message": "This verified metrics page does not exist or is not published.",
        })
    );
    assert_eq!(draft.headers[header::CACHE_CONTROL], "no-store");
    let unpublished_icon = call(&app, "/verified/draft/icon", &[]).await;
    assert_eq!(unpublished_icon.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn first_sale_share_card_is_html_and_svg() {
    let (_database, app) = setup().await;

    let token = "fs_abcdefghijklmnopqrstuvwx";
    let page = call(&app, &format!("/share/first-sale/{token}"), &[]).await;
    assert_eq!(page.status, StatusCode::OK);
    assert_eq!(
        page.headers[header::CONTENT_TYPE],
        "text/html; charset=utf-8"
    );
    assert_eq!(page.headers[header::CACHE_CONTROL], "public, max-age=300");
    let html = page.text();
    assert!(html.contains("<title>Scanner Pro made its first sale</title>"));
    assert!(html.contains(&format!(
        "<meta property=\"og:image\" content=\"https://{HOST}/share/first-sale/{token}.svg\">"
    )));
    assert!(html.contains("$9.99 for monthly on App Store."));

    let svg = call(&app, &format!("/share/first-sale/{token}.svg"), &[]).await;
    assert_eq!(svg.status, StatusCode::OK);
    assert_eq!(
        svg.headers[header::CONTENT_TYPE],
        "image/svg+xml; charset=utf-8"
    );
    assert_eq!(svg.headers[header::CACHE_CONTROL], "public, max-age=3600");
    let body = svg.text();
    assert!(
        body.starts_with("<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"1200\" height=\"630\"")
    );
    assert!(body.contains("FIRST SALE"));
    assert!(body.contains("$9.99"));
    assert!(body.contains("App Store  ·  US  ·  "));

    for path in [
        "/share/first-sale/nope",
        "/share/first-sale/fs_short",
        "/share/first-sale/fs_abcdefghijklmnopqrstuvwx.svg",
    ] {
        let expected = if path.ends_with(".svg") {
            StatusCode::OK
        } else {
            StatusCode::NOT_FOUND
        };
        let answer = call(&app, path, &[]).await;
        assert_eq!(answer.status, expected, "{path}");
    }
    let unknown = call(&app, "/share/first-sale/fs_zzzzzzzzzzzzzzzzzzzzzzzz", &[]).await;
    assert_eq!(unknown.status, StatusCode::NOT_FOUND);
    assert_eq!(unknown.text(), "Not found");
}
