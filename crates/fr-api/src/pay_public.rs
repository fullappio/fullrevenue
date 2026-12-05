//! The hosted web pages at a pay host's own root (`routes/pay.ts` when `app.ts` rewrites a request
//! from `FULLREVENUE_PAY_URL`'s host or a verified custom domain).
//!
//! The TypeScript mounts one Hono app for both shapes: `/pay/...` on the dashboard host, and
//! `/api/…`, `/r/…`, `/<project>/<slug>` on the pay host. The Rust router serves the first shape
//! from [`crate::pay`]; this module registers the same handlers at the second shape's paths so a
//! deployment that answers the pay host at its root needs no rewrite layer.
//!
//! The two `/<project>/<slug>` routes are catch-alls for two- and three-segment paths. A registered
//! route always wins (axum picks a static segment over a parameter one), and the [`RESERVED`] first
//! segments keep an *unregistered* path under an API prefix on the router's bare 404 rather than
//! turning it into a hosted page. Any other pair is a page handler, which answers its own
//! "Page not found" 404 — the TypeScript's `r.get("/:project/:slug")` does the same on the pay host.
//!
//! Nothing is duplicated here: every route points at the handler [`crate::pay`] already owns, so
//! the HTML, redirects and JSON stay identical by construction.

use axum::Router;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};

use crate::AppState;

/// The pay host's own paths (no `/pay` prefix).
pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/checkout", post(crate::pay::checkout))
        .route("/api/discount", post(crate::pay::discount))
        .route("/api/events", post(crate::pay::events))
        .route("/r/{token}", get(crate::pay::redemption_page))
        .route("/{project}/_/success", get(crate::pay::sdk_success))
        .route("/{project}/_/cancel", get(crate::pay::sdk_cancel))
        .route("/{project}/{slug}/success", get(success))
        .route("/{project}/{slug}", get(page))
}

/// `GET /{project}/{slug}` at the root: the purchase-link or funnel page.
async fn page(
    state: State<AppState>,
    Path((project, slug)): Path<(String, String)>,
    uri: Uri,
) -> Response {
    if reserved(&project) {
        return unmatched();
    }
    crate::pay::page(state, Path((project, slug)), uri).await
}

/// `GET /{project}/{slug}/success` at the root: the Stripe return page.
async fn success(
    state: State<AppState>,
    Path((project, slug)): Path<(String, String)>,
    uri: Uri,
    headers: HeaderMap,
    query: Query<std::collections::BTreeMap<String, String>>,
) -> Response {
    if reserved(&project) {
        return unmatched();
    }
    crate::pay::success(state, Path((project, slug)), uri, headers, query).await
}

/// First path segments the root pages must never shadow: every API surface mounted at the root
/// (`/v2/...`, `/v1/...`, the auth/SSO/SCIM routes, the CDN assets, share cards, health probes, the
/// pay API and RevenueCat billing). A registered route already wins over a parameter segment; this
/// keeps an *unregistered* path under those prefixes on the router's bare 404, exactly like the
/// TypeScript host, which never rewrites them to the pay routes.
const RESERVED: &[&str] = &[
    "v2",
    "v1",
    "auth",
    "sso",
    "scim",
    "assets",
    "share",
    "healthz",
    "readyz",
    "pay",
    "api",
    "r",
    "rcbilling",
];

fn reserved(project: &str) -> bool {
    RESERVED.contains(&project)
}

/// The answer the router gave for a path no route matched: 404, no body.
fn unmatched() -> Response {
    StatusCode::NOT_FOUND.into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::routing::get;
    use http::{Request, StatusCode};
    use tower::ServiceExt;

    #[tokio::test]
    async fn a_two_segment_static_route_wins_over_the_catch_all() {
        let pay = Router::new().route("/{project}/{slug}", get(|| async { "param" }));
        let other = Router::new().route("/v2/organizations", get(|| async { "static" }));
        let router = pay.merge(other);
        let response = router
            .oneshot(
                Request::builder()
                    .uri("/v2/organizations")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = axum::body::to_bytes(response.into_body(), 1024)
            .await
            .unwrap();
        assert_eq!(String::from_utf8_lossy(&body), "static");
    }

    async fn body_of(router: &Router, path: &str) -> (StatusCode, String) {
        let response = router
            .clone()
            .oneshot(Request::builder().uri(path).body(Body::empty()).unwrap())
            .await
            .unwrap();
        let status = response.status();
        let body = axum::body::to_bytes(response.into_body(), 65536)
            .await
            .unwrap();
        (status, String::from_utf8_lossy(&body).into_owned())
    }

    /// The root catch-alls must not shadow a registered route: `/v2/organizations` keeps its own
    /// handler (auth, then the database) instead of becoming a purchase-link page.
    ///
    /// The other half of the rule — an *unregistered* two-segment path keeps the router's bare 404
    /// rather than a "page not found" page — needs a database, so `organizations` proves it
    /// on a server without the enterprise extension.
    #[tokio::test]
    async fn the_root_catch_all_does_not_shadow_other_routes() {
        let router = crate::router_with_state(
            crate::AppState::new(None, chrono::Utc::now)
                .with_enterprise(Some(crate::ee::EeConfig::development())),
        );
        for path in ["/v2/organizations", "/v2/enterprise"] {
            let (_, body) = body_of(&router, path).await;
            assert!(!body.contains("<!doctype html>"), "{path}: {body}");
        }
    }

    /// An unknown `/v2/...` path stays inside the v2 surface (the JSON error of
    /// `routes/v2/index.ts`), never a hosted page, and a reserved prefix never becomes a page either.
    #[tokio::test]
    async fn unknown_v2_paths_and_reserved_prefixes_keep_the_api_answers() {
        let router = crate::router_with_state(crate::AppState::new(None, chrono::Utc::now));
        let response = router
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/v2/not/a/registered/route")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = response.status();
        let content_type = response
            .headers()
            .get(http::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned);
        let body = axum::body::to_bytes(response.into_body(), 65536)
            .await
            .unwrap();
        assert!(
            status.is_client_error() || status.is_server_error(),
            "{status}"
        );
        assert_eq!(
            content_type.as_deref(),
            Some("application/json"),
            "{status}"
        );
        assert!(
            !String::from_utf8_lossy(&body).contains("<!doctype html>"),
            "a hosted page answered an unknown v2 path"
        );
        for path in ["/assets/missing", "/share/missing"] {
            let (status, body) = body_of(&router, path).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{path}");
            assert!(body.is_empty(), "{path}: {body}");
        }
    }
}
