//! `fr-api`: one axum router shared by both runtimes.
//!
//! Cloudflare Workers calls this router through `worker`'s `http`/`axum` features; self-host serves
//! the same router with `axum::serve`. Nothing in this crate may depend on either runtime: handlers
//! take plain `http` types and state, exactly like the TypeScript app keeps Hono thin over services.

#![forbid(unsafe_code)]

mod ads;
mod adservices;
mod alerts;
mod api_keys;
mod app_subresources;
mod apple_client;
mod apple_receipts;
mod apps;
pub mod assistant;
mod attribution;
mod audiences;
pub mod auth;
mod benchmarks;
mod billing;
mod catalog;
mod charts;
mod clock;
mod cloudflare;
mod connect;
mod country;
mod currency_grants;
pub mod customer_counts;
mod customers;
mod deep_links;
mod deferred;
mod discounts;
mod ee;
mod error;
mod event_queue;
mod experiments;
mod exports;
mod funnel_ai;
mod funnel_events;
mod funnels;
pub mod fx;
mod galaxy_receipts;
mod google_client;
mod google_notifications;
mod google_receipts;
mod identity;
mod imported_chains;
mod imports;
mod insights_public;
mod integrations_partners;
pub mod journeys;
mod kick;
mod lifecycle;
mod metrics;
mod move_client;
mod moves;
mod notifications;
mod oauth;
pub mod offerings;
mod onboardings;
mod organizations;
mod outreach;
mod paddle_client;
mod paddle_notifications;
mod parquet;
mod pay;
pub mod paywall_ai;
mod paywall_events;
mod paywalls;
mod paywalls_write;
mod product_edits;
mod project_auth;
mod receipts;
mod refunds;
mod rejected;
// WIP: the sample-app download route is not wired yet (no caller), so the bundled module is inert.
mod roku_notifications;
mod roku_receipts;
#[allow(dead_code)]
mod sample_apps;
mod scim;
mod sdk;
mod setup;
pub mod signing;
mod sso;
mod state;
mod store_forward;
mod store_notifications;
mod store_products;
mod store_secrets;
mod stripe_client;
mod stripe_connect;
mod stripe_notifications;
mod stripe_receipts;
mod stripe_writes;
mod subscriber_alias;
mod targeting;
mod tick;
mod transactions;
mod v2;
mod web;
mod web_checkout;
mod web_pages;
pub mod webhook_delivery;
mod webhooks;
mod webhooks_write;

use axum::{Json, Router, routing::get};
use serde_json::{Value, json};

pub use ads::{AdsFuture, AdsTransport};
pub use apple_client::{AppleFuture, AppleGateway};
pub use benchmarks::{
    BenchmarkJobReport, BenchmarkTickError, JobOptions, run_benchmark_job, run_benchmark_tick,
};
pub use billing::{
    BillingTickDeps, BillingTickError, BillingTickReport, GateTickReport, run_billing_tick,
    run_gate_tick,
};
pub use cloudflare::{
    CloudflareAnswer, CloudflareClient, CloudflareConfig, CloudflareError, CloudflareFailureKind,
    CloudflareFuture, CloudflareGateway, CloudflareRequest, CloudflareTransport,
    CloudflareTransportFuture, CustomHostname, REQUEST_TIMEOUT as CLOUDFLARE_REQUEST_TIMEOUT,
};
pub use deferred::{Deferred, DeferredJob, take_deferred};
pub use ee::{EeConfig, EeMode, RegionConfig, RegionDeployment, run_enterprise_tick};
pub use google_client::{
    GoogleJwksSource, JwksFuture, PlayFuture, PlayGateway, PlayTokenError, PlayTokenFuture,
    PlayTokenSource,
};
pub use kick::kicks;
pub use move_client::{
    MoveHttpError, MoveHttpFuture, MoveHttpRequest, MoveHttpResponse, MoveTransport,
};
pub use paddle_client::{PaddleFuture, PaddleGateway};
pub use sso::{SsoFuture, SsoHttpMethod, SsoHttpRequest, SsoHttpResponse, SsoTransport};
pub use state::galaxy_client::{GalaxyFuture, GalaxyGateway};
pub use state::{
    AppState, BillingConfig, Edition, MailFuture, Mailer, NetworkSeams, OutgoingMail, PaywallAi,
    SignupMode, StripeConnectConfig,
};
pub use stripe_client::{StripeFuture, StripeGateway};
pub use tick::{
    FORWARD_RETRY_AFTER_MS, FORWARD_RETRY_FAILED, FORWARD_RETRY_WITHIN_MS, MaintenanceError,
    MaintenanceOptions, MaintenanceReport, ROLLUP_BUDGET_MS, RollupRun, rollup_budget,
    run_maintenance_tick, run_rollup_tick, run_store_tick,
};
pub use v2::insights::{
    DIGEST_HOUR, InsightsDigestError, InsightsDigestReport, digest_open, run_insights_digest,
};
pub use webhook_delivery::{
    HttpError, HttpFuture, HttpRequest, HttpResponse, HttpTransport, run_delivery_prune_tick,
    run_delivery_tick,
};

/// The assistant tools a Worker's Durable Object offers one conversation: the REST API v2 catalog
/// and the executor that runs a tool through this router in process, as `user_id` in `project_id`
/// (audited as the assistant acting for them in `conversation_id`).
pub fn assistant_tool_backend(
    state: &AppState,
    project_id: &str,
    user_id: &str,
    email: Option<String>,
    conversation_id: &str,
    now: chrono::DateTime<chrono::Utc>,
) -> (
    Vec<fr_assistant::ToolSpec>,
    std::sync::Arc<dyn fr_assistant::ExecutorHandle>,
) {
    v2::assistant::in_process_tools(state, project_id, user_id, email, conversation_id, now)
}

/// The application router with its state read from the environment.
pub fn router() -> Router {
    router_with_state(AppState::from_env())
}

/// The application router for an explicit state (tests, and the Worker/self-host adapters).
pub fn router_with_state(state: AppState) -> Router {
    // The SDK surfaces are callable from anywhere (browser and hybrid SDKs); the dashboard routes
    // keep the same-origin cookie model. Same headers as `app.ts`'s `sdkCors`.
    let sdk_routes = Router::new()
        .merge(sdk::routes())
        .merge(offerings::routes())
        .merge(receipts::routes())
        .merge(onboardings::sdk_routes())
        .merge(deep_links::sdk_routes())
        // The SDK middleware's subscriber-token pin (`pinSubscriber`). Store notifications are
        // mounted before the SDK routes in `app.ts` (a Google push carries its own JWT), so they
        // are merged after the layer.
        .route_layer(axum::middleware::from_fn_with_state(
            state.clone(),
            sdk::sdk_auth::subscriber_gate,
        ))
        .merge(notifications::routes())
        .layer(
            tower_http::cors::CorsLayer::new()
                .allow_origin(tower_http::cors::Any)
                .allow_methods(tower_http::cors::Any)
                .allow_headers(tower_http::cors::Any)
                .expose_headers(tower_http::cors::ExposeHeaders::list([
                    axum::http::HeaderName::from_static("x-revenuecat-request-time"),
                    axum::http::HeaderName::from_static("x-revenuecat-etag"),
                    axum::http::HeaderName::from_static("x-signature"),
                ])),
        );
    let mut app = Router::new()
        .route("/", get(root))
        .route("/healthz", get(healthz))
        .route("/readyz", get(readyz))
        .merge(sdk_routes)
        .merge(audiences::routes())
        .merge(catalog::routes())
        .merge(charts::routes())
        .merge(experiments::routes())
        .merge(api_keys::routes())
        .merge(ads::routes())
        .merge(attribution::routes())
        .merge(apps::routes())
        .merge(benchmarks::routes())
        .merge(billing::routes())
        .merge(customers::routes())
        .merge(metrics::routes())
        .merge(paywalls::routes())
        .merge(paywalls_write::routes())
        .merge(onboardings::routes())
        .merge(deep_links::routes())
        .merge(connect::routes())
        .merge(product_edits::routes())
        .merge(store_products::routes())
        .merge(targeting::routes())
        .merge(transactions::routes())
        .merge(setup::routes())
        .merge(auth::routes())
        .merge(web::routes())
        .merge(pay::routes())
        .merge(funnels::routes())
        .merge(discounts::routes())
        .merge(webhooks::routes())
        .merge(webhooks_write::routes())
        // Archive move/export/import routes: the account-level import token and public download
        // are outside `/v2/projects` (mounted before the v2 routes in `app.ts`).
        .merge(imports::routes())
        .merge(exports::routes())
        .merge(integrations_partners::routes())
        .merge(project_auth::routes())
        .merge(app_subresources::routes())
        .merge(stripe_connect::routes())
        .merge(insights_public::routes())
        .merge(identity::routes())
        .merge(oauth::routes())
        .merge(v2::settings::routes())
        .merge(v2::assistant::routes())
        .merge(v2::account_overview::routes())
        .merge(v2::apps_setup::routes())
        .merge(v2::import_v2::routes())
        .merge(moves::routes())
        .merge(lifecycle::routes());
    // The enterprise extension is mounted like `mount()` in `ee/server/index.ts`: always its status
    // route when the environment asks for it, the organization routes only with features.
    if state.enterprise().is_some() {
        app = app.merge(organizations::routes(&state));
        app = app.merge(sso::routes(&state));
        app = app.merge(scim::routes(&state));
    }
    let app = app
        .route(signing::SIGNING_KEY_PATH, get(signing::signing_key))
        // Trusted Entitlements: sign SDK answers when a signer is configured. `route_layer` covers
        // every route above and nothing else; the middleware itself checks `/v1/*`, `/rcbilling/*`.
        .route_layer(axum::middleware::from_fn_with_state(
            state.clone(),
            signing::response_signing,
        ));
    // Every successful write on `/v2/projects/{id}/…` is recorded in `audit_logs` (the Hono
    // middleware on `/v2/projects/:project_id/*`); the gates below answer before it, so a forwarded
    // or refused request is not recorded here.
    let app = app.layer(axum::middleware::from_fn_with_state(
        state.clone(),
        v2::audit::audit_writes,
    ));
    // The move gate is outermost, before signing: a forwarded answer keeps the destination's own
    // signature (`services/archive/gate.ts`).
    let app = app.layer(axum::middleware::from_fn_with_state(
        state.clone(),
        v2::live_gate::live_gate,
    ));
    let app = app.layer(axum::middleware::from_fn_with_state(
        state.clone(),
        moves::forwarding_gate,
    ));
    app.with_state(state)
}

/// What every deployment answers at `/` (same body as `apps/server/src/app.ts`).
async fn root() -> Json<Value> {
    Json(
        json!({ "name": "FullRevenue", "docs": "https://github.com/fullappio/fullrevenue/blob/main/apps/site-rust/static/docs.md" }),
    )
}

/// Liveness: no database, no dependencies.
async fn healthz() -> Json<Value> {
    Json(json!({ "ok": true }))
}

/// Readiness: the database check lands with the deployment adapter's startup; until then this only
/// proves routing.
async fn readyz() -> Json<Value> {
    Json(json!({ "ok": true }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use http::{Request, StatusCode};
    use tower::ServiceExt;

    #[tokio::test]
    async fn root_is_the_public_answer() {
        let res = router()
            .oneshot(Request::builder().uri("/").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        let body = axum::body::to_bytes(res.into_body(), 64 * 1024)
            .await
            .unwrap();
        let v: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(v["name"], "FullRevenue");
    }

    #[tokio::test]
    async fn health_endpoints_answer_200() {
        for path in ["/healthz", "/readyz"] {
            let res = router()
                .oneshot(Request::builder().uri(path).body(Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(res.status(), StatusCode::OK, "{path}");
        }
    }

    #[tokio::test]
    async fn sdk_health_has_no_key_and_the_revenuecat_body() {
        for path in ["/v1/health", "/v1/health/connectivity"] {
            let res = router()
                .oneshot(Request::builder().uri(path).body(Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(res.status(), StatusCode::OK, "{path}");
            assert!(
                res.headers().contains_key("x-revenuecat-request-time"),
                "{path}"
            );
            let body = axum::body::to_bytes(res.into_body(), 64 * 1024)
                .await
                .unwrap();
            let v: Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(v, json!({ "status": "ok" }), "{path}");
        }
    }

    #[tokio::test]
    async fn sdk_routes_answer_cors_like_the_typescript() {
        let app = router_with_state(AppState::new(None, chrono::Utc::now));
        for (method, origin, preflight) in [
            (http::Method::OPTIONS, Some("https://app.example"), true),
            (http::Method::GET, Some("https://app.example"), false),
        ] {
            let mut req = Request::builder().method(method).uri("/v1/health");
            if let Some(origin) = origin {
                req = req.header("origin", origin);
            }
            if preflight {
                req = req
                    .header("access-control-request-method", "GET")
                    .header("access-control-request-headers", "authorization");
            }
            let res = app
                .clone()
                .oneshot(req.body(Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(res.status(), StatusCode::OK);
            assert_eq!(res.headers()["access-control-allow-origin"], "*");
            if preflight {
                assert!(res.headers().contains_key("access-control-allow-methods"));
            } else {
                let exposed = res.headers()["access-control-expose-headers"]
                    .to_str()
                    .unwrap()
                    .to_ascii_lowercase();
                assert!(exposed.contains("x-signature"), "{exposed}");
            }
        }
    }

    #[tokio::test]
    async fn unknown_paths_are_404() {
        let res = router()
            .oneshot(Request::builder().uri("/nope").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::NOT_FOUND);
    }
}
