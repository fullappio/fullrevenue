//! The public, unauthenticated pages on the API host: the paywall asset CDN, Verified Metrics
//! pages and the first-sale share card.
//!
//! Sources: `apps/server/src/routes/assets.ts`, `routes/verified.ts`, `routes/share.ts`,
//! `services/verified.ts`, `services/og-png.ts` and `services/assistant/first-sale.ts`.
//!
//! Wire rules kept: the immutable asset answers (`ETag`, 304, `Content-Security-Policy: sandbox`),
//! the icon set (SVG and PNG; `.heic`/`.webp` names serve the PNG), config blobs by content ref,
//! the published-only Verified Metrics page in HTML/JSON/PNG with its numbers-derived ETag, the
//! project icon by slug, `GET /share/first-sale/{token}[.svg]` and the chart share links
//! `GET /share/charts/{token}`, `…/og.png` and `…/chart.svg` (snapshot pages with ETag revalidation
//! and no-store answers for a revoked link).
//!
//! On Workers, public `GET` answers with a shared max-age go through the Cloudflare edge cache
//! (`caches.default`, the `edge_cache` middleware below). Known gap versus the TypeScript: the
//! in-process cache of drawn chart pages and SVGs is not ported (each request redraws them, which is
//! cheap string building).

use std::collections::BTreeMap;

use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use chrono::{DateTime, Datelike, Utc};
use serde_json::{Value, json};

use crate::AppState;
#[path = "paywall_icons_png.rs"]
mod paywall_icons_png;

use crate::metrics::{HistoryMetric, load_overview, metric_history, monthly_histories};

/// `CACHE` in `routes/verified.ts`.
const PAGE_CACHE: &str = "public, max-age=300, s-maxage=900";
/// `IMMUTABLE` in `routes/assets.ts`.
const IMMUTABLE: &str = "public, max-age=31536000, immutable";
/// `SANDBOX` in `routes/assets.ts`.
const SANDBOX: &str = "default-src 'none'; style-src 'unsafe-inline'; sandbox";

/// The routes this module owns (merged by [`crate::pay`]).
pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/assets/icons/{file}", get(icon))
        .route("/assets/{project_id}/{object}", get(asset))
        .route("/blobs/{reference}", get(blob))
        .route("/verified/{slug}", get(verified_html))
        .route("/verified/{slug}/metrics.json", get(verified_json))
        .route("/verified/{slug}/og.png", get(verified_png))
        .route("/verified/{slug}/icon", get(verified_icon))
        .route("/share/first-sale/{token}", get(first_sale))
        .route("/share/charts/{token}", get(chart_share_page))
        .route("/share/charts/{token}/og.png", get(chart_share_png))
        .route("/share/charts/{token}/chart.svg", get(chart_share_svg))
        .layer(axum::middleware::from_fn(edge_cache))
}

// ---- Edge cache -------------------------------------------------------------------------------
//
// The pages already say how long they may be cached, so the Worker's `caches.default` is the only
// thing missing: a Verified Metrics page is `public, max-age=300, s-maxage=900` (the edge keeps it
// 15 minutes, a browser 5), its icon and PNG the same, while a revoked chart share answers
// `no-store` and a live one `no-cache` (revalidated on every request so a revocation is seen at
// once). The rule is therefore the response's own Cache-Control, never a TTL this module invents:
//
// - only `GET`;
// - only a 200;
// - never `no-store`, `private` or `no-cache`;
// - `s-maxage` (shared caches) wins over `max-age`, and either must be greater than zero.
//
// The key is the request URL (`https://<Host><path>?<query>`), so two custom hostnames serving the
// same page never share an entry, and a query string is part of the key. On wasm32 the middleware
// is the Worker cache; natively it is a no-op (`caches.default` does not exist off Workers).

/// Whether one answer may be stored in the shared edge cache.
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
fn cacheable(method: &axum::http::Method, status: StatusCode, cache_control: Option<&str>) -> bool {
    if method != axum::http::Method::GET || status != StatusCode::OK {
        return false;
    }
    let Some(cache_control) = cache_control else {
        return false;
    };
    let mut shared_ttl: Option<i64> = None;
    let mut max_age: Option<i64> = None;
    for directive in cache_control.split(',') {
        let directive = directive.trim().to_ascii_lowercase();
        if directive == "no-store" || directive == "private" || directive == "no-cache" {
            return false;
        }
        if let Some(value) = directive.strip_prefix("s-maxage=") {
            shared_ttl = value.trim().parse().ok();
        } else if let Some(value) = directive.strip_prefix("max-age=") {
            max_age = value.trim().parse().ok();
        }
    }
    shared_ttl.or(max_age).is_some_and(|seconds| seconds > 0)
}

/// The cache key: the request's URL, never just its path (a custom hostname and the API host serve
/// different projects on the same path shape).
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
fn cache_key(headers: &HeaderMap, uri: &Uri) -> Option<String> {
    let host = headers.get(header::HOST)?.to_str().ok()?.trim();
    if host.is_empty() {
        return None;
    }
    let path = match uri.query() {
        Some(query) => format!("{}?{query}", uri.path()),
        None => uri.path().to_owned(),
    };
    Some(format!("https://{host}{path}"))
}

#[cfg(target_arch = "wasm32")]
async fn edge_cache(request: axum::extract::Request, next: axum::middleware::Next) -> Response {
    // `caches.default` is a JS promise (`!Send`), while axum's middleware service must be `Send`;
    // a Workers isolate is single-threaded, so `SendFuture` carries it like the other wasm seams.
    worker::send::SendFuture::new(edge_cache_worker(request, next)).await
}

#[cfg(target_arch = "wasm32")]
async fn edge_cache_worker(
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    use axum::body::Body;
    use axum::http::Method;

    let key = (request.method() == Method::GET)
        .then(|| cache_key(request.headers(), request.uri()))
        .flatten();
    let Some(key) = key else {
        return next.run(request).await;
    };
    let cache = worker::Cache::default();
    match cache.get(key.as_str(), false).await {
        Ok(Some(hit)) => return Response::from(hit),
        Ok(None) => {}
        // A cache failure never fails the page: the handler answers as if there were no cache.
        Err(error) => worker::console_log!("edge cache: get {key} failed: {error}"),
    }
    let response = next.run(request).await;
    let cache_control = response
        .headers()
        .get(header::CACHE_CONTROL)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);
    if !cacheable(&Method::GET, response.status(), cache_control.as_deref()) {
        return response;
    }
    let (parts, body) = response.into_parts();
    let Ok(bytes) = axum::body::to_bytes(body, 16 * 1024 * 1024).await else {
        return (StatusCode::INTERNAL_SERVER_ERROR, "unreadable page").into_response();
    };
    let mut stored = worker::Response::builder().with_status(parts.status.as_u16());
    // Set the handler's headers: the cache reads Cache-Control to decide the entry's TTL.
    for (name, value) in &parts.headers {
        if let Ok(value) = value.to_str() {
            match stored.clone().with_header(name.as_str(), value) {
                Ok(with_header) => stored = with_header,
                Err(error) => worker::console_log!("edge cache: header {name}: {error}"),
            }
        }
    }
    let stored = stored.body(worker::ResponseBody::Body(bytes.to_vec()));
    if let Err(error) = cache.put(key.as_str(), stored).await {
        worker::console_log!("edge cache: put {key} failed: {error}");
    }
    let mut rebuilt = Response::builder().status(parts.status);
    if let Some(headers) = rebuilt.headers_mut() {
        *headers = parts.headers;
    }
    rebuilt
        .body(Body::from(bytes))
        .unwrap_or_else(|_| (StatusCode::INTERNAL_SERVER_ERROR, "unreadable page").into_response())
}

#[cfg(not(target_arch = "wasm32"))]
async fn edge_cache(request: axum::extract::Request, next: axum::middleware::Next) -> Response {
    // Native servers have no `caches.default`; their proxy owns HTTP caching.
    next.run(request).await
}

// ---- Shared response helpers -------------------------------------------------------------------

fn json_error(status: StatusCode, message: &str, cache: &str) -> Response {
    let mut response = (
        status,
        Json(json!({
            "object": "error",
            "type": "resource_missing",
            "message": message,
        })),
    )
        .into_response();
    if let Ok(value) = HeaderValue::from_str(cache) {
        response.headers_mut().insert(header::CACHE_CONTROL, value);
    }
    response
}

fn not_found(message: &str) -> Response {
    json_error(StatusCode::NOT_FOUND, message, "no-store")
}

/// `send` in `routes/assets.ts`: immutable bytes with a strong ETag and the sandbox CSP.
fn send(
    request_headers: &HeaderMap,
    body: Vec<u8>,
    content_type: &str,
    etag: &str,
    extra: &[(&str, String)],
) -> Response {
    let mut headers = HeaderMap::new();
    if let Ok(value) = HeaderValue::from_str(content_type) {
        headers.insert(header::CONTENT_TYPE, value);
    }
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static(IMMUTABLE));
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_ORIGIN,
        HeaderValue::from_static("*"),
    );
    headers.insert(
        "x-content-type-options",
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(SANDBOX),
    );
    if let Ok(value) = HeaderValue::from_str(etag) {
        headers.insert(header::ETAG, value);
    }
    if let Ok(value) = HeaderValue::from_str(&body.len().to_string()) {
        headers.insert(header::CONTENT_LENGTH, value);
    }
    for (name, value) in extra {
        if let (Ok(name), Ok(value)) = (
            header::HeaderName::from_bytes(name.as_bytes()),
            HeaderValue::from_str(value),
        ) {
            headers.insert(name, value);
        }
    }
    let not_modified = if_none_match(request_headers, etag);
    let mut response = if not_modified {
        headers.remove(header::CONTENT_LENGTH);
        StatusCode::NOT_MODIFIED.into_response()
    } else {
        (StatusCode::OK, body).into_response()
    };
    for (name, value) in headers {
        if let Some(name) = name {
            response.headers_mut().insert(name, value);
        }
    }
    response
}

/// `inm.split(",").map((x) => x.trim().replace(/^W\//, "")).includes(etag)`, `*` included.
fn if_none_match(headers: &HeaderMap, etag: &str) -> bool {
    let Some(value) = headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
    else {
        return false;
    };
    if value.trim() == "*" {
        return true;
    }
    value.split(',').any(|candidate| {
        let candidate = candidate.trim();
        let candidate = candidate.strip_prefix("W/").unwrap_or(candidate);
        candidate == etag
    })
}

fn base64_decode(value: &str) -> Option<Vec<u8>> {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.decode(value).ok()
}

fn hex_digest(value: &str) -> String {
    fr_db::models::sha256_hex(value)
}

/// `deps.apiUrl ?? requestOrigin(c)`, without trailing slashes.
fn origin_of(state: &AppState, headers: &HeaderMap, uri: &Uri) -> String {
    match state.api_url() {
        Some(url) => url.trim_end_matches('/').to_owned(),
        None => crate::offerings::request_origin(headers, uri),
    }
}

// ---- Assets ------------------------------------------------------------------------------------

/// `GET /assets/icons/{file}`: the built-in icons for icon and timeline components.
async fn icon(Path(file): Path<String>, headers: HeaderMap) -> Response {
    static NAME: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let pattern = NAME.get_or_init(|| {
        regex::Regex::new(r"^([a-z0-9_]+)\.(png|svg|heic|webp)$").expect("the icon regex compiles")
    });
    let Some(captures) = pattern.captures(&file) else {
        return icon_missing();
    };
    let name = captures.get(1).map(|m| m.as_str()).unwrap_or("");
    let extension = captures.get(2).map(|m| m.as_str()).unwrap_or("");
    let Some(png) = paywall_icons_png::icon_png(name) else {
        return icon_missing();
    };
    if extension == "svg" {
        let Some(svg) = fr_paywalls::paywall_icon_svg(name, "#000000", 96) else {
            return icon_missing();
        };
        return send(
            &headers,
            svg.into_bytes(),
            "image/svg+xml",
            &format!("\"icon-{name}-svg-1\""),
            &[],
        );
    }
    // `.heic` and `.webp` names serve the PNG: the SDKs decode the bytes, not the extension.
    let Some(bytes) = base64_decode(png) else {
        return icon_missing();
    };
    send(
        &headers,
        bytes,
        "image/png",
        &format!("\"icon-{name}-1\""),
        &[],
    )
}

fn icon_missing() -> Response {
    json_error(
        StatusCode::NOT_FOUND,
        "Icon not found. Icons: see https://github.com/fullappio/fullrevenue/blob/main/apps/site-rust/static/docs/guides/paywalls.md#icons.",
        "no-store",
    )
}

/// `GET /assets/{project_id}/{object}`: an uploaded image or font, immutable by object name.
async fn asset(
    State(state): State<AppState>,
    Path((project_id, object)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    let Some(database_url) = state.database_url() else {
        return not_found("Asset not found.");
    };
    let client = match fr_db::connect(database_url).await {
        Ok(client) => client,
        Err(error) => {
            eprintln!("assets: connect failed: {error}");
            return not_found("Asset not found.");
        }
    };
    let row = match fr_db::sdk_surface::media_asset_by_object(&client, &project_id, &object).await {
        Ok(row) => row,
        Err(error) => {
            eprintln!("assets: reading the asset failed: {error}");
            return not_found("Asset not found.");
        }
    };
    let Some(row) = row else {
        return not_found("Asset not found.");
    };
    let Some(bytes) = base64_decode(&row.data_base64) else {
        return not_found("Asset not found.");
    };
    let mut extra: Vec<(&str, String)> = Vec::new();
    if let (Some(width), Some(height)) = (row.width, row.height) {
        extra.push(("x-image-width", width.to_string()));
        extra.push(("x-image-height", height.to_string()));
    }
    send(
        &headers,
        bytes,
        &row.content_type,
        &format!("\"{}\"", row.id),
        &extra,
    )
}

/// `GET /blobs/{ref}`: remote-config blobs by content ref (public, no credentials).
async fn blob(
    State(state): State<AppState>,
    Path(reference): Path<String>,
    headers: HeaderMap,
) -> Response {
    let Some(database_url) = state.database_url() else {
        return not_found("Blob not found.");
    };
    let client = match fr_db::connect(database_url).await {
        Ok(client) => client,
        Err(error) => {
            eprintln!("blobs: connect failed: {error}");
            return not_found("Blob not found.");
        }
    };
    match fr_db::sdk_surface::config_blob(&client, &reference).await {
        Ok(Some(data)) => send(
            &headers,
            data.into_bytes(),
            "application/json",
            &format!("\"{reference}\""),
            &[],
        ),
        Ok(None) => not_found("Blob not found."),
        Err(error) => {
            eprintln!("blobs: reading the blob failed: {error}");
            not_found("Blob not found.")
        }
    }
}

// ---- Verified Metrics --------------------------------------------------------------------------

const METRIC_LABELS: [(&str, &str, &str, &str); 6] = [
    ("mrr", "MRR", "$", "Monthly recurring revenue"),
    ("revenue", "Revenue", "$", "Last 28 days"),
    (
        "active_subscriptions",
        "Active subscriptions",
        "#",
        "Paid, right now",
    ),
    ("active_trials", "Active trials", "#", "Right now"),
    ("new_customers", "New customers", "#", "Last 28 days"),
    ("active_users", "Active customers", "#", "Last 28 days"),
];
const LINE_MONTHS: i64 = 12;

fn label_of(id: &str) -> Option<(&'static str, &'static str, &'static str)> {
    METRIC_LABELS
        .iter()
        .find(|(metric, _, _, _)| *metric == id)
        .map(|(_, name, unit, caption)| (*name, *unit, *caption))
}

/// `chartTypeOf`: a stored type this build knows, else the default.
fn chart_type_of(value: &str) -> &'static str {
    match value {
        "numbers_only" => "numbers_only",
        "line" => "line",
        _ => "number_sparkline",
    }
}

fn metric_id_of(id: &str) -> Option<HistoryMetric> {
    HistoryMetric::parse(id)
}

#[derive(Debug, Clone)]
struct PublicMetric {
    id: String,
    name: String,
    unit: String,
    caption: String,
    value: f64,
    sparkline: Vec<f64>,
    history: Vec<(String, f64)>,
}

struct PublicPage {
    slug: String,
    display_name: String,
    chart_type: &'static str,
    metrics: Vec<PublicMetric>,
    computed_at: i64,
    icon_url: Option<String>,
    store_links_app_store: Option<String>,
    store_links_play_store: Option<String>,
}

impl PublicPage {
    fn json(&self) -> Value {
        json!({
            "slug": self.slug,
            "display_name": self.display_name,
            "chart_type": self.chart_type,
            "metrics": self.metrics.iter().map(|metric| json!({
                "id": metric.id,
                "name": metric.name,
                "unit": metric.unit,
                "caption": metric.caption,
                "value": metric.value,
                "sparkline": metric.sparkline,
                "history": metric.history.iter()
                    .map(|(date, value)| json!({ "date": date, "value": value }))
                    .collect::<Vec<_>>(),
            })).collect::<Vec<_>>(),
            "computed_at": self.computed_at,
            "icon_url": self.icon_url,
            "store_links": {
                "app_store": self.store_links_app_store,
                "play_store": self.store_links_play_store,
            },
        })
    }
}

/// `publicPage`: production only, the visible metrics in the stored order.
async fn public_page(
    state: &AppState,
    slug: &str,
    now: DateTime<Utc>,
    origin: &str,
) -> Result<Option<(PublicPage, crate::metrics::OverviewValues)>, String> {
    let Some(database_url) = state.database_url() else {
        return Err("no database".to_owned());
    };
    let client = fr_db::connect(database_url)
        .await
        .map_err(|error| error.to_string())?;
    let Some(row) = fr_db::sdk_surface::verified_page(&client, slug)
        .await
        .map_err(|error| error.to_string())?
    else {
        return Ok(None);
    };
    if row.status != "published" {
        return Ok(None);
    }
    let visible: Vec<(String, bool)> = row
        .metrics
        .as_array()
        .map(|metrics| {
            metrics
                .iter()
                .filter_map(|metric| {
                    let id = metric.get("id")?.as_str()?.to_owned();
                    let visible = metric
                        .get("visible")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    label_of(&id).map(|_| (id, visible))
                })
                .filter(|(_, visible)| *visible)
                .collect()
        })
        .unwrap_or_default();
    let chart_type = chart_type_of(&row.chart_type);
    let overview = load_overview(&client, &row.project_id, now, false)
        .await
        .map_err(|error| format!("{error:?}"))?;

    let mut sparklines: BTreeMap<String, Vec<f64>> = BTreeMap::new();
    if chart_type == "number_sparkline" {
        for (id, _) in &visible {
            let Some(metric) = metric_id_of(id) else {
                continue;
            };
            match metric_history(&client, &row.project_id, now, metric, 28, false).await {
                Ok(history) => {
                    let values = history
                        .values
                        .map(|points| points.into_iter().map(|point| point.value).collect())
                        .unwrap_or_default();
                    sparklines.insert(id.clone(), values);
                }
                Err(error) => eprintln!("verified: history for {id} failed: {error:?}"),
            }
        }
    }
    let mut histories: BTreeMap<String, Vec<(String, f64)>> = BTreeMap::new();
    if chart_type == "line" && !visible.is_empty() {
        let ids: Vec<HistoryMetric> = visible
            .iter()
            .filter_map(|(id, _)| metric_id_of(id))
            .collect();
        match monthly_histories(&client, &row.project_id, now, &ids, LINE_MONTHS, false).await {
            Ok(months) => {
                for (id, _) in &visible {
                    let points = months.get(id).and_then(Value::as_array).map(|points| {
                        points
                            .iter()
                            .filter_map(|point| {
                                Some((
                                    point.get("date")?.as_str()?.to_owned(),
                                    point.get("value")?.as_f64()?,
                                ))
                            })
                            .collect()
                    });
                    histories.insert(id.clone(), points.unwrap_or_default());
                }
            }
            Err(error) => eprintln!("verified: monthly histories failed: {error:?}"),
        }
    }
    let mut icon_url = None;
    if row.show_icon
        && let Some(asset_id) = &row.icon_asset_id
        && fr_db::sdk_surface::image_asset(&client, &row.project_id, asset_id)
            .await
            .ok()
            .flatten()
            .is_some()
    {
        // The asset id versions the URL, so a new icon is not hidden behind a cached old one.
        icon_url = Some(format!(
            "{}/verified/{}/icon?v={asset_id}",
            origin.trim_end_matches('/'),
            row.slug
        ));
    }
    let metrics = visible
        .iter()
        .map(|(id, _)| {
            let (name, unit, caption) = label_of(id).expect("visible metrics are known");
            PublicMetric {
                id: id.clone(),
                name: name.to_owned(),
                unit: unit.to_owned(),
                caption: caption.to_owned(),
                value: overview.metric(id).unwrap_or(0.0),
                sparkline: sparklines.get(id).cloned().unwrap_or_default(),
                history: histories.get(id).cloned().unwrap_or_default(),
            }
        })
        .collect();
    let (app_store, play_store) = if row.show_store_links {
        (row.app_store_url.clone(), row.play_store_url.clone())
    } else {
        (None, None)
    };
    Ok(Some((
        PublicPage {
            slug: row.slug,
            display_name: row.display_name,
            chart_type,
            metrics,
            computed_at: now.timestamp_millis(),
            icon_url,
            store_links_app_store: app_store,
            store_links_play_store: play_store,
        },
        overview,
    )))
}

fn esc(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

/// `formatMetric`: the compact form for cards (`$12.3K`) or the whole number with separators.
fn format_metric(unit: &str, value: f64, compact: bool) -> String {
    let prefix = if unit == "$" { "$" } else { "" };
    if compact && value.abs() >= 10_000.0 {
        let (number, suffix) = if value.abs() >= 1_000_000.0 {
            (value / 1_000_000.0, "M")
        } else {
            (value / 1_000.0, "K")
        };
        let decimals = if number >= 100.0 { 0 } else { 1 };
        return format!("{prefix}{number:.decimals$}{suffix}");
    }
    let rounded = (value + 0.5).floor();
    format!("{prefix}{}", group_digits(rounded as i64))
}

fn group_digits(value: i64) -> String {
    let digits = value.abs().to_string();
    let mut out = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    if value < 0 { format!("-{out}") } else { out }
}

fn spark_svg(values: &[f64]) -> String {
    if values.len() < 2 {
        return String::new();
    }
    let (w, h) = (240.0_f64, 44.0_f64);
    let min = values.iter().copied().fold(f64::INFINITY, f64::min);
    let max = values.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let span = if max - min == 0.0 { 1.0 } else { max - min };
    let points: Vec<(f64, f64)> = values
        .iter()
        .enumerate()
        .map(|(index, value)| {
            (
                (index as f64 / (values.len() - 1) as f64) * (w - 6.0) + 3.0,
                h - 4.0 - ((value - min) / span) * (h - 8.0),
            )
        })
        .collect();
    let mut d = String::new();
    for (index, (x, y)) in points.iter().enumerate() {
        if index == 0 {
            d.push_str(&format!("M{x:.1} {y:.1}"));
        } else {
            d.push_str(&format!("L{x:.1} {y:.1}"));
        }
    }
    let (lx, ly) = *points.last().expect("two points");
    format!(
        "<svg viewBox=\"0 0 {w:.0} {h:.0}\" width=\"100%\" height=\"{h:.0}\" preserveAspectRatio=\"none\" aria-hidden=\"true\"><path d=\"{d} L{lx:.1} {h:.0} L3 {h:.0} Z\" fill=\"var(--spark-fill)\"/><path d=\"{d}\" fill=\"none\" stroke=\"var(--fg)\" stroke-width=\"1.25\" vector-effect=\"non-scaling-stroke\"/><rect x=\"{:.1}\" y=\"{:.1}\" width=\"6\" height=\"6\" fill=\"var(--accent)\"/></svg>",
        lx - 3.0,
        ly - 3.0
    )
}

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

fn month_label(value: &str) -> String {
    let month = value
        .get(5..7)
        .and_then(|month| month.parse::<usize>().ok())
        .and_then(|month| MONTHS.get(month.saturating_sub(1)))
        .copied()
        .unwrap_or("");
    let year = value.get(2..4).unwrap_or("");
    format!("{month} {year}")
}

fn line_svg(metric: &PublicMetric) -> String {
    let points = &metric.history;
    if points.len() < 2 {
        return "<div class=\"cap nohist\">No monthly history for this metric.</div>".to_owned();
    }
    let (w, h, top, bottom) = (320.0_f64, 120.0_f64, 8.0_f64, 22.0_f64);
    let values: Vec<f64> = points.iter().map(|(_, value)| *value).collect();
    let min = values.iter().copied().fold(0.0_f64, f64::min);
    let max = values.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let span = if max - min == 0.0 { 1.0 } else { max - min };
    let xy: Vec<(f64, f64)> = values
        .iter()
        .enumerate()
        .map(|(index, value)| {
            (
                (index as f64 / (values.len() - 1) as f64) * (w - 8.0) + 4.0,
                top + (h - top - bottom) * (1.0 - (value - min) / span),
            )
        })
        .collect();
    let mut d = String::new();
    for (index, (x, y)) in xy.iter().enumerate() {
        if index == 0 {
            d.push_str(&format!("M{x:.1} {y:.1}"));
        } else {
            d.push_str(&format!("L{x:.1} {y:.1}"));
        }
    }
    let base = h - bottom;
    let (lx, ly) = *xy.last().expect("two points");
    let peak = format_metric(&metric.unit, max, true);
    let label = format!(
        "{} by month from {} to {}: {}",
        metric.name,
        month_label(&points[0].0),
        month_label(&points[points.len() - 1].0),
        points
            .iter()
            .map(|(_, value)| format_metric(&metric.unit, *value, false))
            .collect::<Vec<_>>()
            .join(", ")
    );
    let circles: String = xy
        .iter()
        .map(|(x, y)| format!("<circle cx=\"{x:.1}\" cy=\"{y:.1}\" r=\"1.6\" fill=\"var(--fg)\"/>"))
        .collect();
    format!(
        "<svg class=\"line\" viewBox=\"0 0 {w:.0} {h:.0}\" width=\"100%\" height=\"{h:.0}\" preserveAspectRatio=\"none\" role=\"img\" aria-label=\"{}\"><line x1=\"0\" x2=\"{w:.0}\" y1=\"{top:.0}\" y2=\"{top:.0}\" stroke=\"var(--border)\" stroke-dasharray=\"2 3\" vector-effect=\"non-scaling-stroke\"/><line x1=\"0\" x2=\"{w:.0}\" y1=\"{base:.1}\" y2=\"{base:.1}\" stroke=\"var(--border)\" vector-effect=\"non-scaling-stroke\"/><path d=\"{d} L{lx:.1} {base:.1} L4 {base:.1} Z\" fill=\"var(--spark-fill)\"/><path d=\"{d}\" fill=\"none\" stroke=\"var(--fg)\" stroke-width=\"1.5\" vector-effect=\"non-scaling-stroke\"/>{circles}<rect x=\"{:.1}\" y=\"{:.1}\" width=\"7\" height=\"7\" fill=\"var(--accent)\"/></svg><div class=\"axis\"><span>{}</span><span>Peak {}</span><span>{}</span></div>",
        esc(&label),
        lx - 3.5,
        ly - 3.5,
        esc(&month_label(&points[0].0)),
        esc(&peak),
        esc(&month_label(&points[points.len() - 1].0)),
    )
}

fn chart_of(page: &PublicPage, metric: &PublicMetric) -> String {
    match page.chart_type {
        "numbers_only" => String::new(),
        "line" => line_svg(metric),
        _ => spark_svg(&metric.sparkline),
    }
}

fn html(page: &PublicPage, url: &str) -> String {
    let title = format!("{}: verified metrics", page.display_name);
    let desc = if page.metrics.is_empty() {
        "Verified revenue metrics".to_owned()
    } else {
        page.metrics
            .iter()
            .take(3)
            .map(|metric| {
                format!(
                    "{} {}",
                    metric.name,
                    format_metric(&metric.unit, metric.value, false)
                )
            })
            .collect::<Vec<_>>()
            .join(" · ")
    };
    let when = DateTime::from_timestamp_millis(page.computed_at)
        .map(|at| at.format("%Y-%m-%d %H:%M").to_string())
        .unwrap_or_default()
        + " UTC";
    let cells: String = page
        .metrics
        .iter()
        .map(|metric| {
            format!(
                "<div class=\"cell\"><div class=\"label\">{}</div><div class=\"value\">{}</div><div class=\"cap\">{}</div>{}</div>",
                esc(&metric.name),
                esc(&format_metric(&metric.unit, metric.value, false)),
                esc(&metric.caption),
                chart_of(page, metric),
            )
        })
        .collect();
    let mut links = String::new();
    if let Some(link) = &page.store_links_app_store {
        links.push_str(&format!(
            "<a class=\"btn\" href=\"{}\" rel=\"noopener\">App Store</a>",
            esc(link)
        ));
    }
    if let Some(link) = &page.store_links_play_store {
        links.push_str(&format!(
            "<a class=\"btn\" href=\"{}\" rel=\"noopener\">Google Play</a>",
            esc(link)
        ));
    }
    let icon = page
        .icon_url
        .as_ref()
        .map(|icon| format!("<img class=\"icon\" src=\"{}\" alt=\"\">", esc(icon)))
        .unwrap_or_default();
    let body = if page.metrics.is_empty() {
        "<div class=\"empty\">No metrics are shown on this page.</div>".to_owned()
    } else {
        format!("<div class=\"grid\">{cells}</div>")
    };
    format!(
        r#"<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<title>{}</title><meta name="description" content="{}"><link rel="canonical" href="{}">
<meta property="og:title" content="{}"><meta property="og:description" content="{}"><meta property="og:type" content="website"><meta property="og:url" content="{}">
<meta property="og:image" content="{}/og.png"><meta property="og:image:width" content="1200"><meta property="og:image:height" content="630"><meta name="twitter:card" content="summary_large_image">
<link rel="preconnect" href="https://fonts.googleapis.com"><link href="https://fonts.googleapis.com/css2?family=Manrope:wght@500;600&family=Geist+Mono:wght@400;500&display=swap" rel="stylesheet">
<style>
:root{{--bg:#fff;--panel:#fff;--fg:#0A0A0A;--fg-2:#525252;--fg-3:#737373;--border:#E5E5E5;--accent:#F7B500;--spark-fill:rgba(10,10,10,.05);color-scheme:light dark}}
@media (prefers-color-scheme:dark){{:root{{--bg:#0A0A0A;--panel:#111;--fg:#FAFAFA;--fg-2:#A3A3A3;--fg-3:#8A8A8A;--border:#262626;--spark-fill:rgba(250,250,250,.06)}}}}
*{{box-sizing:border-box}}body{{margin:0;background:var(--bg);color:var(--fg);font:500 14px/20px Manrope,-apple-system,system-ui,sans-serif;letter-spacing:-.005em}}
main{{max-width:1040px;margin:0 auto;padding:56px 16px}}
.top{{display:flex;align-items:center;gap:16px;margin-bottom:32px;flex-wrap:wrap}}.icon{{width:56px;height:56px;border:1px solid var(--border);object-fit:cover}}
h1{{margin:0;font-size:34px;line-height:42px;font-weight:600;letter-spacing:-.035em}}.badge{{display:inline-flex;align-items:center;gap:8px;font:600 11px/16px Manrope;text-transform:uppercase;letter-spacing:.06em;color:var(--fg-3)}}
.dot{{width:8px;height:8px;border-radius:50%;background:var(--accent)}}.links{{margin-left:auto;display:flex;gap:8px}}
.btn{{height:32px;display:inline-flex;align-items:center;padding:0 12px;border:1px solid var(--border);background:var(--panel);color:var(--fg);text-decoration:none;font:600 12px/16px Manrope;text-transform:uppercase;letter-spacing:.05em}}
.grid{{position:relative;display:grid;grid-template-columns:repeat(3,1fr);border:1px solid var(--border);background:var(--panel)}}
.grid:before,.grid:after{{content:"";position:absolute;width:9px;height:9px;border:0 solid var(--fg)}}.grid:before{{top:-5px;left:-5px;border-top-width:1px;border-left-width:1px}}.grid:after{{bottom:-5px;right:-5px;border-bottom-width:1px;border-right-width:1px}}
.cell{{padding:20px 20px 16px;border-right:1px solid var(--border);border-bottom:1px solid var(--border)}}.cell:nth-child(3n){{border-right:0}}
.label{{font:600 11px/16px Manrope;text-transform:uppercase;letter-spacing:.06em;color:var(--fg-3)}}.value{{font-size:34px;line-height:42px;font-weight:600;letter-spacing:-.035em;font-variant-numeric:tabular-nums;margin-top:8px}}
.cap{{color:var(--fg-3);font-size:12px;margin-bottom:12px}}.nohist{{margin:24px 0 0}}
.t-line .grid{{grid-template-columns:repeat(2,1fr)}}.t-line .cell:nth-child(3n){{border-right:1px solid var(--border)}}.t-line .cell:nth-child(2n){{border-right:0}}.t-line .cell{{padding:24px 24px 20px}}
.axis{{display:flex;justify-content:space-between;color:var(--fg-3);font:400 11px/16px "Geist Mono",ui-monospace,monospace;margin-top:4px}}
.t-numbers_only .cap{{margin-bottom:0}}footer{{margin-top:24px;color:var(--fg-3);font:400 12px/18px "Geist Mono",ui-monospace,monospace;display:flex;justify-content:space-between;gap:16px;flex-wrap:wrap}}
footer a{{color:var(--fg-2)}}.empty{{padding:40px;color:var(--fg-2);border:1px solid var(--border)}}
@media (max-width:760px){{.grid,.t-line .grid{{grid-template-columns:1fr}}.cell,.t-line .cell,.t-line .cell:nth-child(3n){{border-right:0}}.links{{margin-left:0}}h1{{font-size:28px;line-height:34px}}}}
</style></head><body class="t-{}"><main>
<div class="top">{icon}<div><div class="badge"><span class="dot"></span>Verified by FullRevenue</div><h1>{}</h1></div><div class="links">{links}</div></div>
{body}
<footer><span>Production data computed by FullRevenue from store receipts and notifications. Updated {}.</span><a href="https://github.com/fullappio/fullrevenue">FullRevenue</a></footer>
</main></body></html>"#,
        esc(&title),
        esc(&desc),
        esc(url),
        esc(&title),
        esc(&desc),
        esc(url),
        esc(url),
        page.chart_type,
        esc(&page.display_name),
        esc(&when),
    )
}

// ---- The 5x7 raster and PNG encoder (services/og-png.ts) ---------------------------------------

type Rgb = (u8, u8, u8);

fn hex(value: &str) -> Rgb {
    let parse = |range: std::ops::Range<usize>| {
        u8::from_str_radix(value.get(range).unwrap_or("00"), 16).unwrap_or(0)
    };
    (parse(1..3), parse(3..5), parse(5..7))
}

/// `GLYPHS`: 5x7 rows per character, "1" = ink.
fn glyph(ch: char) -> &'static str {
    match ch.to_ascii_uppercase() {
        'A' => "01110 10001 10001 11111 10001 10001 10001",
        'B' => "11110 10001 10001 11110 10001 10001 11110",
        'C' => "01110 10001 10000 10000 10000 10001 01110",
        'D' => "11110 10001 10001 10001 10001 10001 11110",
        'E' => "11111 10000 10000 11110 10000 10000 11111",
        'F' => "11111 10000 10000 11110 10000 10000 10000",
        'G' => "01110 10001 10000 10111 10001 10001 01111",
        'H' => "10001 10001 10001 11111 10001 10001 10001",
        'I' => "01110 00100 00100 00100 00100 00100 01110",
        'J' => "00111 00010 00010 00010 00010 10010 01100",
        'K' => "10001 10010 10100 11000 10100 10010 10001",
        'L' => "10000 10000 10000 10000 10000 10000 11111",
        'M' => "10001 11011 10101 10101 10001 10001 10001",
        'N' => "10001 10001 11001 10101 10011 10001 10001",
        'O' => "01110 10001 10001 10001 10001 10001 01110",
        'P' => "11110 10001 10001 11110 10000 10000 10000",
        'Q' => "01110 10001 10001 10001 10101 10010 01101",
        'R' => "11110 10001 10001 11110 10100 10010 10001",
        'S' => "01111 10000 10000 01110 00001 00001 11110",
        'T' => "11111 00100 00100 00100 00100 00100 00100",
        'U' => "10001 10001 10001 10001 10001 10001 01110",
        'V' => "10001 10001 10001 10001 10001 01010 00100",
        'W' => "10001 10001 10001 10101 10101 10101 01010",
        'X' => "10001 10001 01010 00100 01010 10001 10001",
        'Y' => "10001 10001 01010 00100 00100 00100 00100",
        'Z' => "11111 00001 00010 00100 01000 10000 11111",
        '0' => "01110 10001 10011 10101 11001 10001 01110",
        '1' => "00100 01100 00100 00100 00100 00100 01110",
        '2' => "01110 10001 00001 00010 00100 01000 11111",
        '3' => "11111 00010 00100 00010 00001 10001 01110",
        '4' => "00010 00110 01010 10010 11111 00010 00010",
        '5' => "11111 10000 11110 00001 00001 10001 01110",
        '6' => "00110 01000 10000 11110 10001 10001 01110",
        '7' => "11111 00001 00010 00100 01000 01000 01000",
        '8' => "01110 10001 10001 01110 10001 10001 01110",
        '9' => "01110 10001 10001 01111 00001 00010 01100",
        '$' => "00100 01111 10100 01110 00101 11110 00100",
        '.' => "00000 00000 00000 00000 00000 01100 01100",
        ',' => "00000 00000 00000 00000 01100 00100 01000",
        '%' => "11001 11010 00010 00100 01000 01011 10011",
        '-' => "00000 00000 00000 11111 00000 00000 00000",
        '+' => "00000 00100 00100 11111 00100 00100 00000",
        '/' => "00001 00010 00010 00100 01000 01000 10000",
        ':' => "00000 01100 01100 00000 01100 01100 00000",
        '\'' => "00100 00100 01000 00000 00000 00000 00000",
        '&' => "01100 10010 10100 01000 10101 10010 01101",
        '(' => "00010 00100 01000 01000 01000 00100 00010",
        ')' => "01000 00100 00010 00010 00010 00100 01000",
        '!' => "00100 00100 00100 00100 00100 00000 00100",
        '?' => "01110 10001 00001 00010 00100 00000 00100",
        '#' => "01010 01010 11111 01010 11111 01010 01010",
        '_' => "00000 00000 00000 00000 00000 00000 11111",
        _ => "00000 00000 00000 00000 00000 00000 00000",
    }
}

struct Raster {
    width: usize,
    height: usize,
    px: Vec<u8>,
}

impl Raster {
    fn new(width: usize, height: usize, background: Rgb) -> Self {
        let mut px = vec![0_u8; width * height * 3];
        for pixel in px.chunks_exact_mut(3) {
            pixel[0] = background.0;
            pixel[1] = background.1;
            pixel[2] = background.2;
        }
        Self { width, height, px }
    }

    fn rect(&mut self, x: f64, y: f64, w: f64, h: f64, color: Rgb) {
        let x0 = x.round().max(0.0) as i64;
        let y0 = y.round().max(0.0) as i64;
        let x1 = (x + w).round().min(self.width as f64) as i64;
        let y1 = (y + h).round().min(self.height as f64) as i64;
        for yy in y0..y1 {
            for xx in x0..x1 {
                let index = (yy as usize * self.width + xx as usize) * 3;
                self.px[index] = color.0;
                self.px[index + 1] = color.1;
                self.px[index + 2] = color.2;
            }
        }
    }

    fn line(&mut self, ax: f64, ay: f64, bx: f64, by: f64, thickness: f64, color: Rgb) {
        let steps = ((bx - ax).hypot(by - ay)).ceil().max(1.0) as i64;
        for index in 0..=steps {
            let t = index as f64 / steps as f64;
            self.rect(
                ax + (bx - ax) * t - thickness / 2.0,
                ay + (by - ay) * t - thickness / 2.0,
                thickness,
                thickness,
                color,
            );
        }
    }

    fn text_width(text: &str, scale: usize) -> usize {
        let chars = text.chars().count();
        (chars * 6 * scale).saturating_sub(scale)
    }

    fn text(&mut self, x: f64, y: f64, text: &str, scale: usize, color: Rgb) {
        let mut cx = x;
        for ch in text.chars() {
            let rows = glyph(ch);
            for (ry, row) in rows.split(' ').enumerate() {
                for (rx, bit) in row.chars().enumerate() {
                    if bit == '1' {
                        self.rect(
                            cx + (rx * scale) as f64,
                            y + (ry * scale) as f64,
                            scale as f64,
                            scale as f64,
                            color,
                        );
                    }
                }
            }
            cx += (6 * scale) as f64;
        }
    }

    fn fit(text: &str, scale: usize, max_width: usize) -> String {
        if Self::text_width(text, scale) <= max_width {
            return text.to_owned();
        }
        let mut chars: Vec<char> = text.chars().collect();
        while !chars.is_empty() {
            let candidate = format!("{}..", chars.iter().collect::<String>());
            if Self::text_width(&candidate, scale) <= max_width {
                break;
            }
            chars.pop();
        }
        format!("{}..", chars.iter().collect::<String>().trim_end())
    }
}

fn crc32(parts: &[&[u8]]) -> u32 {
    let mut table = [0_u32; 256];
    for (index, entry) in table.iter_mut().enumerate() {
        let mut value = index as u32;
        for _ in 0..8 {
            value = if value & 1 != 0 {
                0xedb8_8320 ^ (value >> 1)
            } else {
                value >> 1
            };
        }
        *entry = value;
    }
    let mut crc = 0xffff_ffff_u32;
    for part in parts {
        for byte in *part {
            crc = table[((crc ^ u32::from(*byte)) & 0xff) as usize] ^ (crc >> 8);
        }
    }
    crc ^ 0xffff_ffff
}

fn png_chunk(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(12 + data.len());
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    out.extend_from_slice(&crc32(&[&kind[..], data]).to_be_bytes());
    out
}

fn encode_png(raster: &Raster) -> Vec<u8> {
    use std::io::Write;
    let row = raster.width * 3;
    let mut raw = Vec::with_capacity((row + 1) * raster.height);
    for y in 0..raster.height {
        raw.push(0);
        raw.extend_from_slice(&raster.px[y * row..(y + 1) * row]);
    }
    let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(&raw).expect("deflate into memory");
    let idat = encoder.finish().expect("finish deflate");
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&(raster.width as u32).to_be_bytes());
    ihdr.extend_from_slice(&(raster.height as u32).to_be_bytes());
    ihdr.extend_from_slice(&[8, 2, 0, 0, 0]);
    let mut out = vec![137, 80, 78, 71, 13, 10, 26, 10];
    out.extend_from_slice(&png_chunk(b"IHDR", &ihdr));
    out.extend_from_slice(&png_chunk(b"IDAT", &idat));
    out.extend_from_slice(&png_chunk(b"IEND", &[]));
    out
}

/// `ogImage`: the 1200x630 link preview.
fn og_image(page: &PublicPage) -> Vec<u8> {
    let (w, h, m) = (1200.0_f64, 630.0_f64, 64.0_f64);
    let ink = hex("#0A0A0A");
    let fg3 = hex("#737373");
    let border = hex("#E5E5E5");
    let gold = hex("#F7B500");
    let mut raster = Raster::new(1200, 630, hex("#FFFFFF"));
    // Badge and title.
    raster.rect(m, m + 4.0, 14.0, 14.0, gold);
    raster.text(m + 28.0, m + 4.0, "VERIFIED BY FULLREVENUE", 2, fg3);
    let scale = if Raster::text_width(&page.display_name, 9) <= (w - 2.0 * m) as usize {
        9
    } else {
        6
    };
    let upper = page.display_name.to_uppercase();
    raster.text(
        m,
        m + 48.0,
        &Raster::fit(&upper, scale, (w - 2.0 * m) as usize),
        scale,
        ink,
    );
    // Up to three metrics in a hairline grid with crosshair corners.
    let shown: Vec<&PublicMetric> = page.metrics.iter().take(3).collect();
    let top = 250.0_f64;
    let bottom = h - m - 40.0;
    let (gx, gw) = (m, w - 2.0 * m);
    raster.rect(gx, top, gw, 1.0, border);
    raster.rect(gx, bottom, gw, 1.0, border);
    raster.rect(gx, top, 1.0, bottom - top, border);
    raster.rect(gx + gw - 1.0, top, 1.0, bottom - top, border);
    raster.rect(gx - 6.0, top - 6.0, 13.0, 2.0, ink);
    raster.rect(gx - 6.0, top - 6.0, 2.0, 13.0, ink);
    raster.rect(gx + gw - 7.0, bottom + 5.0, 13.0, 2.0, ink);
    raster.rect(gx + gw + 4.0, bottom - 6.0, 2.0, 13.0, ink);
    let cell_width = gw / shown.len().max(1) as f64;
    for (index, metric) in shown.iter().enumerate() {
        let x = gx + index as f64 * cell_width;
        if index > 0 {
            raster.rect(x, top, 1.0, bottom - top, border);
        }
        let name = Raster::fit(&metric.name.to_uppercase(), 2, (cell_width - 56.0) as usize);
        raster.text(x + 28.0, top + 28.0, &name, 2, fg3);
        let value = format_metric(&metric.unit, metric.value, true);
        let scale = if Raster::text_width(&value, 7) <= (cell_width - 56.0) as usize {
            7
        } else {
            5
        };
        raster.text(x + 28.0, top + 64.0, &value, scale, ink);
        let points: Vec<f64> = match page.chart_type {
            "line" => metric.history.iter().map(|(_, value)| *value).collect(),
            "numbers_only" => Vec::new(),
            _ => metric.sparkline.clone(),
        };
        if points.len() >= 2 {
            let sx = x + 28.0;
            let sw = cell_width - 56.0;
            let sy = bottom - 90.0;
            let sh = 60.0;
            let min = points.iter().copied().fold(f64::INFINITY, f64::min);
            let max = points.iter().copied().fold(f64::NEG_INFINITY, f64::max);
            let span = if max - min == 0.0 { 1.0 } else { max - min };
            let at = |index: usize| {
                (
                    sx + (index as f64 / (points.len() - 1) as f64) * sw,
                    sy + sh - ((points[index] - min) / span) * sh,
                )
            };
            for index in 1..points.len() {
                let (ax, ay) = at(index - 1);
                let (bx, by) = at(index);
                raster.line(ax, ay, bx, by, 3.0, ink);
            }
            let (lx, ly) = at(points.len() - 1);
            raster.rect(lx - 6.0, ly - 6.0, 12.0, 12.0, gold);
        }
    }
    if shown.is_empty() {
        raster.text(gx + 28.0, top + 40.0, "NO METRICS SHOWN", 3, fg3);
    }
    raster.text(
        m,
        h - m - 14.0,
        &Raster::fit(
            &format!("VERIFIED/{}", page.slug).to_uppercase(),
            2,
            (w - 2.0 * m) as usize,
        ),
        2,
        fg3,
    );
    encode_png(&raster)
}

// ---- Chart share card (services/charts/share.ts `cardPng`) ----------------------------------

/// `cardPngBase64`: the PNG preview stored in `chart_shares.image`, standard base64.
pub(crate) fn card_png_base64(snapshot: &fr_charts::share::ChartSnapshot) -> String {
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD.encode(card_png(snapshot))
}

/// `cardPng`: the 1200x630 link preview as a PNG (no fonts on Workers: the 5x7 pixel font).
pub(crate) fn card_png(snapshot: &fr_charts::share::ChartSnapshot) -> Vec<u8> {
    use fr_charts::share::{SnapshotType, StatSnap, format_value, layout};
    let (w, h, m) = (1200.0_f64, 630.0_f64, 64.0_f64);
    // The 5x7 font has no en dash, middle dot or minus sign.
    let px = |text: &str| {
        text.replace(['–', '—', '−'], "-")
            .replace(" · ", " / ")
            .replace('·', "/")
    };
    let ink = hex("#0A0A0A");
    let fg3 = hex("#737373");
    let border = hex("#E5E5E5");
    let gold = hex("#F7B500");
    let mut raster = Raster::new(1200, 630, hex("#FFFFFF"));
    raster.rect(m, m - 8.0, 14.0, 14.0, gold);
    raster.text(
        m + 28.0,
        m - 8.0,
        &Raster::fit(&px(&snapshot.project).to_uppercase(), 2, 640),
        2,
        fg3,
    );
    raster.text(
        m,
        m + 24.0,
        &Raster::fit(&px(&snapshot.title).to_uppercase(), 6, 700),
        6,
        ink,
    );
    let context = if snapshot.context.is_empty() {
        String::new()
    } else {
        format!(" · {}", snapshot.context.join(" · "))
    };
    let subtitle = format!(
        "{}{context}{}",
        range_text(snapshot),
        if snapshot.environment == "sandbox" {
            " · SANDBOX"
        } else {
            ""
        }
    );
    raster.text(
        m,
        m + 82.0,
        &Raster::fit(&px(&subtitle).to_uppercase(), 2, (w - 2.0 * m) as usize),
        2,
        fg3,
    );
    let headline: Option<&StatSnap> = snapshot.stats.first();
    if let Some(stat) = headline {
        let label = Raster::fit(
            &px(&format!("{} · {}", stat.label, stat.kind)).to_uppercase(),
            2,
            360,
        );
        raster.text(
            w - m - Raster::text_width(&label, 2) as f64,
            m - 8.0,
            &label,
            2,
            fg3,
        );
        let value = format_value(stat.value, stat.unit, &snapshot.currency, stat.precision)
            .replace('−', "-");
        let scale = if Raster::text_width(&value, 6) <= 380 {
            6
        } else {
            4
        };
        raster.text(
            w - m - Raster::text_width(&value, scale) as f64,
            m + 24.0,
            &value,
            scale,
            ink,
        );
    }
    let top = 200.0_f64;
    let bottom = h - m - 30.0;
    let left = m;
    let right = w - m;
    raster.rect(left, top, right - left, 1.0, border);
    raster.rect(left, bottom, right - left, 1.0, border);
    raster.rect(left - 6.0, top - 6.0, 13.0, 2.0, ink);
    raster.rect(left - 6.0, top - 6.0, 2.0, 13.0, ink);
    raster.rect(right - 7.0, bottom + 5.0, 13.0, 2.0, ink);
    raster.rect(right + 4.0, bottom - 6.0, 2.0, 13.0, ink);
    let color_of = |index: usize| -> Rgb {
        if snapshot.series.len() == 1 {
            ink
        } else if snapshot.series[index].other {
            fg3
        } else {
            hex(LIGHT_SERIES[index % 5])
        }
    };
    if snapshot.type_ == SnapshotType::Cohort {
        if let Some(cohort) = &snapshot.cohort {
            let rows = cohort.rows.len().saturating_sub(8);
            let shown = &cohort.rows[rows..];
            let cols = cohort.columns.len().min(12);
            let max = shown
                .iter()
                .flat_map(|row| row.cells.iter().skip(1).take(cols.saturating_sub(1)))
                .filter_map(|value| *value)
                .fold(0.0_f64, f64::max);
            let cw = (right - left) / cols.max(1) as f64;
            let rh = (bottom - top - 8.0) / shown.len().max(1) as f64;
            for (i, row) in shown.iter().enumerate() {
                for (k, value) in row.cells.iter().take(cols).enumerate() {
                    let Some(value) = value else { continue };
                    if k == 0 || *value <= 0.0 || max <= 0.0 {
                        continue;
                    }
                    let t = 0.08 + 0.7 * (value / max);
                    let level = (255.0 - (255.0 - 10.0) * t).round() as u8;
                    raster.rect(
                        left + cw * k as f64 + 1.0,
                        top + 4.0 + rh * i as f64 + 1.0,
                        cw - 2.0,
                        rh - 2.0,
                        (level, level, level),
                    );
                }
            }
        }
    } else if !snapshot.periods.is_empty() {
        let area = fr_charts::share::Box4::new(
            left + 8.0,
            top + 12.0,
            right - left - 16.0,
            bottom - top - 24.0,
        );
        let g = layout(snapshot, &area);
        if g.ticks.contains(&0.0) {
            raster.rect(left, g.zero, right - left, 1.0, border);
        }
        let n = snapshot.periods.len();
        match snapshot.type_ {
            SnapshotType::Line => {
                for (si, series) in snapshot.series.iter().enumerate() {
                    for index in 1..n {
                        let (a, b) = (series.values[index - 1], series.values[index]);
                        let (Some(a), Some(b)) = (a, b) else {
                            continue;
                        };
                        raster.line(
                            g.x(index - 1),
                            g.y(a),
                            g.x(index),
                            g.y(b),
                            4.0,
                            if snapshot.series.len() == 1 && snapshot.periods[index].incomplete {
                                gold
                            } else {
                                color_of(si)
                            },
                        );
                    }
                }
                let last = if snapshot.series.len() == 1 {
                    snapshot.series[0].values[n - 1]
                } else {
                    None
                };
                if let Some(last) = last {
                    raster.rect(g.x(n - 1) - 7.0, g.y(last) - 7.0, 14.0, 14.0, gold);
                }
            }
            SnapshotType::StackedArea => {
                let (x0, x1) = (g.x(0), g.x(n - 1));
                let mut pixel = x0.floor();
                while pixel <= x1.ceil() {
                    let f = if n > 1 && x1 != x0 {
                        ((pixel - x0) / (x1 - x0)) * (n - 1) as f64
                    } else {
                        0.0
                    };
                    let i = (f.floor() as usize).min(n - 1);
                    let j = (i + 1).min(n - 1);
                    let t = f - i as f64;
                    if let Some(stacks) = &g.stacks {
                        for (si, _) in snapshot.series.iter().enumerate() {
                            let (Some(a), Some(b)) = (stacks[i][si], stacks[j][si]) else {
                                continue;
                            };
                            let from = a.0 + (b.0 - a.0) * t;
                            let to = a.1 + (b.1 - a.1) * t;
                            raster.rect(
                                pixel,
                                g.y(from).min(g.y(to)),
                                1.0,
                                (g.y(from) - g.y(to)).abs(),
                                color_of(si),
                            );
                        }
                    }
                    pixel += 1.0;
                }
            }
            _ => {
                let bar_width = 3.0_f64.max(36.0_f64.min(
                    (g.band() * 0.62)
                        / if snapshot.type_ == SnapshotType::Column && snapshot.series.len() > 1 {
                            snapshot.series.len() as f64
                        } else {
                            1.0
                        },
                ));
                for index in 0..n {
                    if let Some(stacks) = &g.stacks {
                        for (si, range) in stacks[index].iter().enumerate() {
                            let Some((from, to)) = range else { continue };
                            if from == to {
                                continue;
                            }
                            raster.rect(
                                g.x(index) - bar_width / 2.0,
                                g.y(*from).min(g.y(*to)) + 1.0,
                                bar_width,
                                ((g.y(*from) - g.y(*to)).abs() - 2.0).max(1.0),
                                color_of(si),
                            );
                        }
                    } else {
                        for (si, series) in snapshot.series.iter().enumerate() {
                            let Some(value) = series.values[index] else {
                                continue;
                            };
                            let bx = if snapshot.series.len() == 1 {
                                g.x(index) - bar_width / 2.0
                            } else {
                                g.x(index)
                                    - (bar_width * snapshot.series.len() as f64
                                        + 2.0 * (snapshot.series.len() as f64 - 1.0))
                                        / 2.0
                                    + si as f64 * (bar_width + 2.0)
                            };
                            raster.rect(
                                bx,
                                g.zero.min(g.y(value)),
                                bar_width,
                                (g.zero - g.y(value)).abs().max(1.0),
                                if snapshot.series.len() == 1
                                    && snapshot.periods[index].incomplete
                                    && index == n - 1
                                {
                                    gold
                                } else {
                                    color_of(si)
                                },
                            );
                        }
                    }
                }
            }
        }
        if snapshot.series.len() > 1 {
            let mut lx = m;
            for (si, series) in snapshot.series.iter().take(6).enumerate() {
                let label = Raster::fit(&px(&series.label).to_uppercase(), 2, 150);
                raster.rect(lx, h - m - 4.0, 12.0, 12.0, color_of(si));
                raster.text(lx + 20.0, h - m - 3.0, &label, 2, fg3);
                lx += 20.0 + Raster::text_width(&label, 2) as f64 + 28.0;
            }
        }
    }
    let brand = "FULLREVENUE";
    raster.text(
        w - m - Raster::text_width(brand, 2) as f64,
        h - m - 3.0,
        brand,
        2,
        ink,
    );
    encode_png(&raster)
}

const LIGHT_SERIES: [&str; 5] = ["#2A78D6", "#EB6834", "#1BAF7A", "#4A3AA7", "#E87BA4"];

fn range_text(snapshot: &fr_charts::share::ChartSnapshot) -> String {
    let format = |day: &str| -> String {
        chrono::NaiveDate::parse_from_str(day, "%Y-%m-%d")
            .map(|date| {
                format!(
                    "{} {}, {}",
                    [
                        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct",
                        "Nov", "Dec"
                    ][date.month0() as usize],
                    date.day(),
                    date.year()
                )
            })
            .unwrap_or_else(|_| day.to_owned())
    };
    format!(
        "{} - {}",
        format(&snapshot.start_date),
        format(&snapshot.end_date)
    )
}

// ---- Chart share links (GET /share/charts/{token}[.svg|/og.png]) ----------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
enum ChartShareKind {
    Html,
    Svg,
    Png,
}

async fn chart_share_page(
    State(state): State<AppState>,
    Path(token): Path<String>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    chart_share_answer(state, token, headers, uri, ChartShareKind::Html).await
}

async fn chart_share_svg(
    State(state): State<AppState>,
    Path(token): Path<String>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    chart_share_answer(state, token, headers, uri, ChartShareKind::Svg).await
}

async fn chart_share_png(
    State(state): State<AppState>,
    Path(token): Path<String>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    chart_share_answer(state, token, headers, uri, ChartShareKind::Png).await
}

fn chart_share_headers() -> HeaderMap {
    let mut out = HeaderMap::new();
    out.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    out.insert(
        header::HeaderName::from_static("x-robots-tag"),
        HeaderValue::from_static("noindex"),
    );
    out.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    out
}

fn html_response(mut headers: HeaderMap, body: String, status: StatusCode) -> Response {
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    (status, headers, body).into_response()
}

/// `charts(c, kind)` in `routes/share.ts`: the page, its SVG and its PNG, read by token hash on
/// every request so a revoked link answers 410 at once; `ETag` revalidation, never a cached 200.
async fn chart_share_answer(
    state: AppState,
    token: String,
    headers: HeaderMap,
    uri: Uri,
    kind: ChartShareKind,
) -> Response {
    static TOKEN: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let valid =
        TOKEN.get_or_init(|| regex::Regex::new(r"^cs_[A-Za-z0-9_-]{32}$").expect("token regex"));
    let if_none_match = headers
        .get(header::IF_NONE_MATCH)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);
    let row = if valid.is_match(&token) {
        match state.database_url() {
            Some(url) => match fr_db::connect(url).await {
                Ok(client) => fr_db::sdk_surface::chart_share_by_hash(&client, &sha256_hex(&token))
                    .await
                    .ok()
                    .flatten()
                    .map(|row| (client, row)),
                Err(_) => None,
            },
            None => None,
        }
    } else {
        None
    };
    let base = chart_share_headers();
    let Some((client, row)) = row else {
        let mut headers = base;
        headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        return match kind {
            ChartShareKind::Html => html_response(
                headers,
                fr_charts::share::gone_html(false),
                StatusCode::NOT_FOUND,
            ),
            _ => (StatusCode::NOT_FOUND, headers).into_response(),
        };
    };
    if row.revoked_at.is_some() {
        let mut headers = base;
        headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        return match kind {
            ChartShareKind::Html => {
                html_response(headers, fr_charts::share::gone_html(true), StatusCode::GONE)
            }
            _ => (StatusCode::GONE, headers).into_response(),
        };
    }
    let Ok(snapshot) =
        serde_json::from_value::<fr_charts::share::ChartSnapshot>(row.snapshot.clone())
    else {
        let mut headers = base;
        headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        return (StatusCode::NOT_FOUND, headers).into_response();
    };
    let etag = format!(
        "\"{}-{}-{}\"",
        row.id,
        match kind {
            ChartShareKind::Html => "html",
            ChartShareKind::Svg => "svg",
            ChartShareKind::Png => "png",
        },
        snapshot.computed_at
    );
    let mut headers = base;
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    if let Ok(value) = HeaderValue::from_str(&etag) {
        headers.insert(header::ETAG, value);
    }
    let matches = if_none_match.is_some_and(|given| {
        given
            .split(',')
            .map(|part| part.trim().trim_start_matches("W/"))
            .any(|part| part == etag)
    });
    if matches {
        return (StatusCode::NOT_MODIFIED, headers).into_response();
    }
    match kind {
        ChartShareKind::Png => {
            let image = match row.image {
                Some(image) => image,
                None => {
                    let image = card_png_base64(&snapshot);
                    let _ =
                        fr_db::sdk_surface::save_chart_share_image(&client, &row.id, &image).await;
                    image
                }
            };
            use base64::Engine as _;
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(image)
                .unwrap_or_default();
            headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("image/png"));
            (StatusCode::OK, headers, bytes).into_response()
        }
        ChartShareKind::Svg => {
            headers.insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static("image/svg+xml; charset=utf-8"),
            );
            headers.insert(
                header::CONTENT_SECURITY_POLICY,
                HeaderValue::from_static("default-src 'none'; style-src 'unsafe-inline'"),
            );
            (
                StatusCode::OK,
                headers,
                fr_charts::share::card_svg(&snapshot),
            )
                .into_response()
        }
        ChartShareKind::Html => {
            headers.insert(
                header::CONTENT_SECURITY_POLICY,
                HeaderValue::from_static(
                    "default-src 'none'; img-src 'self' data:; style-src 'unsafe-inline' https://fonts.googleapis.com; font-src https://fonts.gstatic.com; base-uri 'none'; form-action 'none'; frame-ancestors 'none'",
                ),
            );
            let origin = origin_of(&state, &headers, &uri);
            html_response(
                headers,
                fr_charts::share::share_html(&snapshot, &format!("{origin}/share/charts/{token}")),
                StatusCode::OK,
            )
        }
    }
}

fn sha256_hex(text: &str) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(text.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

// ---- Verified routes ---------------------------------------------------------------------------

enum Kind {
    Html,
    Json,
    Png,
}

impl Kind {
    fn as_str(&self) -> &'static str {
        match self {
            Self::Html => "html",
            Self::Json => "json",
            Self::Png => "png",
        }
    }
}

async fn verified_page(
    state: &AppState,
    headers: &HeaderMap,
    uri: &Uri,
    slug: &str,
    kind: Kind,
) -> Response {
    let now = state.now();
    let origin = origin_of(state, headers, uri);
    let page = match public_page(state, slug, now, &origin).await {
        Ok(Some((page, _overview))) => page,
        Ok(None) => {
            let mut response =
                not_found("This verified metrics page does not exist or is not published.");
            response
                .headers_mut()
                .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            return response;
        }
        Err(error) => {
            eprintln!("verified: building the page failed: {error}");
            return not_found("This verified metrics page does not exist or is not published.");
        }
    };
    let page_url = format!("{origin}/verified/{}", page.slug);
    let (bytes, content_type) = match kind {
        Kind::Json => (
            serde_json::to_vec(&json!({
                "object": "verified_metrics_page",
                "url": page_url,
                "slug": page.json()["slug"],
                "display_name": page.json()["display_name"],
                "chart_type": page.json()["chart_type"],
                "metrics": page.json()["metrics"],
                "computed_at": page.json()["computed_at"],
                "icon_url": page.json()["icon_url"],
                "store_links": page.json()["store_links"],
            }))
            .unwrap_or_default(),
            "application/json; charset=utf-8",
        ),
        Kind::Png => (og_image(&page), "image/png"),
        Kind::Html => (
            html(&page, &page_url).into_bytes(),
            "text/html; charset=utf-8",
        ),
    };
    let mut etag_source = page.json();
    if let Value::Object(map) = &mut etag_source {
        map.insert("computed_at".to_owned(), json!(0));
    }
    let etag = format!(
        "\"{}\"",
        &hex_digest(&format!(
            "{}:{}",
            kind.as_str(),
            serde_json::to_string(&etag_source).unwrap_or_default()
        ))[..32]
    );
    let mut response = if if_none_match(headers, &etag) {
        StatusCode::NOT_MODIFIED.into_response()
    } else {
        (StatusCode::OK, Body::from(bytes)).into_response()
    };
    let response_headers = response.headers_mut();
    if let Ok(value) = HeaderValue::from_str(content_type) {
        response_headers.insert(header::CONTENT_TYPE, value);
    }
    response_headers.insert(header::CACHE_CONTROL, HeaderValue::from_static(PAGE_CACHE));
    if let Ok(value) = HeaderValue::from_str(&etag) {
        response_headers.insert(header::ETAG, value);
    }
    response_headers.insert(
        "x-content-type-options",
        HeaderValue::from_static("nosniff"),
    );
    response_headers.insert(
        header::ACCESS_CONTROL_ALLOW_ORIGIN,
        HeaderValue::from_static("*"),
    );
    if matches!(kind, Kind::Html) {
        response_headers.insert(
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static(
                "default-src 'none'; img-src 'self' https: data:; style-src 'unsafe-inline' https://fonts.googleapis.com; font-src https://fonts.gstatic.com; base-uri 'none'; form-action 'none'; frame-ancestors 'none'",
            ),
        );
    }
    response
}

async fn verified_html(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    verified_page(&state, &headers, &uri, &slug, Kind::Html).await
}

async fn verified_json(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    verified_page(&state, &headers, &uri, &slug, Kind::Json).await
}

async fn verified_png(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    verified_page(&state, &headers, &uri, &slug, Kind::Png).await
}

/// `GET /verified/{slug}/icon`: the project icon, by slug (never the project-scoped asset URL).
async fn verified_icon(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    headers: HeaderMap,
) -> Response {
    let Some(database_url) = state.database_url() else {
        return not_found("This verified metrics page does not exist or is not published.");
    };
    let client = match fr_db::connect(database_url).await {
        Ok(client) => client,
        Err(_) => {
            return not_found("This verified metrics page does not exist or is not published.");
        }
    };
    let Ok(Some(row)) = fr_db::sdk_surface::verified_page(&client, &slug).await else {
        return not_found("This verified metrics page does not exist or is not published.");
    };
    if row.status != "published" || !row.show_icon {
        return not_found("This verified metrics page does not exist or is not published.");
    }
    let Some(asset_id) = row.icon_asset_id else {
        return not_found("This verified metrics page does not exist or is not published.");
    };
    let Ok(Some(asset)) =
        fr_db::sdk_surface::image_asset(&client, &row.project_id, &asset_id).await
    else {
        return not_found("This verified metrics page does not exist or is not published.");
    };
    let Some(bytes) = base64_decode(&asset.data_base64) else {
        return not_found("This verified metrics page does not exist or is not published.");
    };
    let etag = format!("\"{}\"", asset.id);
    let mut response = if if_none_match(&headers, &etag) {
        StatusCode::NOT_MODIFIED.into_response()
    } else {
        (StatusCode::OK, Body::from(bytes)).into_response()
    };
    let response_headers = response.headers_mut();
    if let Ok(value) = HeaderValue::from_str(&asset.content_type) {
        response_headers.insert(header::CONTENT_TYPE, value);
    }
    response_headers.insert(header::CACHE_CONTROL, HeaderValue::from_static(PAGE_CACHE));
    if let Ok(value) = HeaderValue::from_str(&etag) {
        response_headers.insert(header::ETAG, value);
    }
    response_headers.insert(
        "x-content-type-options",
        HeaderValue::from_static("nosniff"),
    );
    response_headers.insert(
        header::ACCESS_CONTROL_ALLOW_ORIGIN,
        HeaderValue::from_static("*"),
    );
    response_headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("default-src 'none'; sandbox"),
    );
    response
}

// ---- First-sale share card ---------------------------------------------------------------------

const STORE_NAMES: [(&str, &str); 11] = [
    ("app_store", "App Store"),
    ("mac_app_store", "Mac App Store"),
    ("play_store", "Google Play"),
    ("amazon", "Amazon Appstore"),
    ("stripe", "Stripe"),
    ("test_store", "Test Store"),
    ("promotional", "Promotional"),
    ("rc_billing", "Web"),
    ("paddle", "Paddle"),
    ("roku", "Roku"),
    ("galaxy", "Galaxy Store"),
];

struct FirstSale {
    project_name: String,
    product: String,
    store: String,
    country: Option<String>,
    amount: Option<f64>,
    currency: Option<String>,
    revenue_usd: f64,
    purchased_at: i64,
}

impl FirstSale {
    fn from_value(value: &Value) -> Self {
        let string = |key: &str| {
            value
                .get(key)
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned()
        };
        Self {
            project_name: string("project_name"),
            product: string("product"),
            store: string("store"),
            country: value
                .get("country")
                .and_then(Value::as_str)
                .map(str::to_owned),
            amount: value.get("amount").and_then(Value::as_f64),
            currency: value
                .get("currency")
                .and_then(Value::as_str)
                .map(str::to_owned),
            revenue_usd: value
                .get("revenue_usd")
                .and_then(Value::as_f64)
                .unwrap_or(0.0),
            purchased_at: value
                .get("purchased_at")
                .and_then(Value::as_i64)
                .unwrap_or(0),
        }
    }

    fn store_name(&self) -> &str {
        STORE_NAMES
            .iter()
            .find(|(store, _)| *store == self.store)
            .map(|(_, name)| *name)
            .unwrap_or(&self.store)
    }

    /// `priceText`: the amount in its currency, else the USD revenue.
    fn price_text(&self) -> String {
        if let (Some(amount), Some(currency)) = (self.amount, self.currency.as_deref()) {
            let symbol = match currency {
                "USD" => Some("$"),
                "EUR" => Some("€"),
                "GBP" => Some("£"),
                "JPY" => Some("¥"),
                _ => None,
            };
            if let Some(symbol) = symbol {
                let decimals = if currency == "JPY" { 0 } else { 2 };
                return format!("{symbol}{amount:.decimals$}");
            }
            return format!("{amount} {currency}");
        }
        format!("${:.2}", self.revenue_usd)
    }

    fn when(&self) -> String {
        DateTime::from_timestamp_millis(self.purchased_at)
            .map(|at| {
                format!(
                    "{} {}, {}",
                    MONTHS[at.month0() as usize],
                    at.day(),
                    at.year()
                )
            })
            .unwrap_or_default()
    }
}

fn first_sale_svg(card: &FirstSale) -> String {
    let meta = [
        card.store_name().to_owned(),
        card.country.clone().unwrap_or_default(),
        card.when(),
    ]
    .into_iter()
    .filter(|part| !part.is_empty())
    .collect::<Vec<_>>()
    .join("  ·  ");
    let name = truncate_chars(&card.project_name, 28, 27);
    let product = truncate_chars(&card.product, 44, 43);
    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="1200" height="630" viewBox="0 0 1200 630">
<rect width="1200" height="630" fill="#FFFFFF"/>
<rect x="40" y="40" width="1120" height="550" fill="none" stroke="#E5E5E5" stroke-width="2"/>
<path d="M40 64V40h24M1160 566v24h-24" fill="none" stroke="#0A0A0A" stroke-width="2"/>
<g font-family="Manrope, ui-sans-serif, system-ui, -apple-system, Segoe UI, Helvetica, Arial, sans-serif">
<text x="96" y="140" font-size="22" font-weight="600" letter-spacing="2.6" fill="#737373">FIRST SALE</text>
<circle cx="250" cy="132" r="7" fill="#F7B500"/>
<text x="96" y="252" font-size="76" font-weight="600" letter-spacing="-3" fill="#0A0A0A">{}</text>
<text x="96" y="330" font-size="34" font-weight="500" fill="#525252">just made its first sale.</text>
<text x="96" y="456" font-size="92" font-weight="600" letter-spacing="-3.5" fill="#0A0A0A">{}</text>
<text x="96" y="512" font-family="Geist Mono, ui-monospace, SFMono-Regular, Menlo, monospace" font-size="24" fill="#737373">{}  ·  {}</text>
<text x="1104" y="548" text-anchor="end" font-size="26" font-weight="600" letter-spacing="-0.8" fill="#0A0A0A">FullRevenue</text>
<circle cx="1118" cy="540" r="5" fill="#F7B500"/>
</g>
</svg>"##,
        esc(&name),
        esc(&card.price_text()),
        esc(&product),
        esc(&meta),
    )
}

/// `value.length > max ? value.slice(0, cut) + "…" : value` (JavaScript slices UTF-16 units).
fn truncate_chars(value: &str, max: usize, cut: usize) -> String {
    let units = value.encode_utf16().count();
    if units > max {
        format!("{}…", fr_core::js::truncate_utf16(value, cut))
    } else {
        value.to_owned()
    }
}

fn first_sale_html(card: &FirstSale, page_url: &str, image_url: &str) -> String {
    let title = format!("{} made its first sale", card.project_name);
    let desc = format!(
        "{} for {} on {}. Powered by FullRevenue.",
        card.price_text(),
        card.product,
        card.store_name()
    );
    format!(
        r##"<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<title>{}</title><meta name="description" content="{}">
<meta property="og:type" content="website"><meta property="og:title" content="{}"><meta property="og:description" content="{}">
<meta property="og:url" content="{}"><meta property="og:image" content="{}"><meta property="og:image:width" content="1200"><meta property="og:image:height" content="630">
<meta name="twitter:card" content="summary_large_image"><meta name="twitter:title" content="{}"><meta name="twitter:description" content="{}"><meta name="twitter:image" content="{}">
<style>body{{margin:0;min-height:100vh;display:grid;place-items:center;background:#fff;color:#0a0a0a;font:500 15px/1.5 Manrope,ui-sans-serif,system-ui,sans-serif}}@media (prefers-color-scheme:dark){{body{{background:#0a0a0a;color:#fafafa}}}}main{{width:min(1200px,100% - 32px);display:flex;flex-direction:column;gap:16px}}img{{width:100%;height:auto;border:1px solid #e5e5e5}}a{{color:inherit}}</style>
</head><body><main><img src="{}" alt="{}" width="1200" height="630"><p>{} <a href="https://github.com/fullappio/fullrevenue">FullRevenue</a></p></main></body></html>"##,
        esc(&title),
        esc(&desc),
        esc(&title),
        esc(&desc),
        esc(page_url),
        esc(image_url),
        esc(&title),
        esc(&desc),
        esc(image_url),
        esc(image_url),
        esc(&format!("{title}: {desc}")),
        esc(&desc),
    )
}

/// `GET /share/first-sale/{token}` (HTML) and `.../{token}.svg` (the 1200x630 card).
async fn first_sale(
    State(state): State<AppState>,
    Path(token): Path<String>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    let svg = token.ends_with(".svg");
    let id = token.strip_suffix(".svg").unwrap_or(&token);
    static TOKEN: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let valid = TOKEN.get_or_init(|| {
        regex::Regex::new(r"^fs_[A-Za-z0-9_-]{20,40}$").expect("the token regex compiles")
    });
    if !valid.is_match(id) {
        return (StatusCode::NOT_FOUND, "Not found").into_response();
    }
    let Some(database_url) = state.database_url() else {
        return (StatusCode::NOT_FOUND, "Not found").into_response();
    };
    let client = match fr_db::connect(database_url).await {
        Ok(client) => client,
        Err(_) => return (StatusCode::NOT_FOUND, "Not found").into_response(),
    };
    let Ok(Some((card_id, data))) = fr_db::sdk_surface::first_sale_card(&client, id).await else {
        return (StatusCode::NOT_FOUND, "Not found").into_response();
    };
    if data.get("skipped").and_then(Value::as_bool) == Some(true) {
        return (StatusCode::NOT_FOUND, "Not found").into_response();
    }
    let card = FirstSale::from_value(&data);
    let origin = origin_of(&state, &headers, &uri);
    if svg {
        let mut response = (StatusCode::OK, first_sale_svg(&card)).into_response();
        let response_headers = response.headers_mut();
        response_headers.insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("image/svg+xml; charset=utf-8"),
        );
        response_headers.insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static("public, max-age=3600"),
        );
        response_headers.insert(
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static("default-src 'none'; style-src 'unsafe-inline'"),
        );
        return response;
    }
    let page_url = format!("{origin}/share/first-sale/{card_id}");
    let image_url = format!("{origin}/share/first-sale/{card_id}.svg");
    let mut response = (
        StatusCode::OK,
        first_sale_html(&card, &page_url, &image_url),
    )
        .into_response();
    let response_headers = response.headers_mut();
    response_headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    response_headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("public, max-age=300"),
    );
    response
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::Method;

    #[test]
    fn only_a_public_cacheable_get_enters_the_edge_cache() {
        let ok = StatusCode::OK;
        assert!(cacheable(
            &Method::GET,
            ok,
            Some("public, max-age=300, s-maxage=900")
        ));
        assert!(cacheable(&Method::GET, ok, Some("public, max-age=300")));
        assert!(cacheable(&Method::GET, ok, Some("max-age=0, s-maxage=60")));
        // A POST is never cached, even when its answer says it could be.
        assert!(!cacheable(&Method::POST, ok, Some("public, max-age=300")));
        // Only a 200: a 304, a 404 or a 410 is not an entry.
        for status in [
            StatusCode::NOT_MODIFIED,
            StatusCode::NOT_FOUND,
            StatusCode::GONE,
        ] {
            assert!(!cacheable(
                &Method::GET,
                status,
                Some("public, max-age=300")
            ));
        }
        // The revoked chart share and every error answer are `no-store`.
        assert!(!cacheable(&Method::GET, ok, Some("no-store, max-age=300")));
        // A chart share that is live revalidates on every request (`no-cache`).
        assert!(!cacheable(&Method::GET, ok, Some("no-cache")));
        assert!(!cacheable(&Method::GET, ok, Some("private, max-age=300")));
        // No duration, no entry; the edge cache itself needs one.
        assert!(!cacheable(&Method::GET, ok, None));
        assert!(!cacheable(&Method::GET, ok, Some("public")));
        assert!(!cacheable(
            &Method::GET,
            ok,
            Some("public, max-age=0, s-maxage=0")
        ));
    }

    #[test]
    fn the_cache_key_is_the_url_with_its_host_and_query() {
        let mut headers = HeaderMap::new();
        headers.insert(header::HOST, HeaderValue::from_static("pay.example.com"));
        let uri: Uri = "/verified/acme?ref=x".parse().unwrap();
        assert_eq!(
            cache_key(&headers, &uri).as_deref(),
            Some("https://pay.example.com/verified/acme?ref=x")
        );
        let bare: Uri = "/share/charts/cs_abc".parse().unwrap();
        assert_eq!(
            cache_key(&headers, &bare).as_deref(),
            Some("https://pay.example.com/share/charts/cs_abc")
        );
        // Two hostnames serving the same path never share an entry.
        headers.insert(header::HOST, HeaderValue::from_static("up.vocostar.com"));
        assert_eq!(
            cache_key(&headers, &bare).as_deref(),
            Some("https://up.vocostar.com/share/charts/cs_abc")
        );
        // No Host (never in practice) means no cache rather than a shared key.
        assert_eq!(cache_key(&HeaderMap::new(), &bare), None);
    }
}
